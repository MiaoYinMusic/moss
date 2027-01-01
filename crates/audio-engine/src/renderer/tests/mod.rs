//! Test audio rendering and MIDI behavior.

use std::sync::{Arc, Mutex};

use moss_project_model::{Bpm, TimeSignature};
use rtrb::RingBuffer;

use super::*;
use crate::engine::playback_plan::{Fade, Plan, PlanClip, PlanControl, PlanNote};
use crate::processor::{NoteEvent, NoteKind};
use crate::renderer::live_input::LiveQueue;
use crate::renderer::track::PeakMeter;
use crate::test_synth::TestSynth;

const RATE: f64 = 48_000.0;
const BEAT: Ticks = TICKS_PER_QUARTER;
/// At 125 bpm, so every tick of 960 to the beat is a whole number of frames.
const FRAMES_PER_BEAT: usize = 23_040;
/// One 960th of a beat.
const T: Ticks = BEAT / 960;

type Log = Arc<Mutex<Vec<(i64, u8, NoteKind)>>>;

/// Records the absolute frame of every event it receives.
struct Recorder {
    log: Log,
    drops: Arc<Mutex<usize>>,
}

impl AudioProcessor for Recorder {
    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        _deadline: Instant,
        left: &mut [f32],
        _right: &mut [f32],
    ) {
        assert!(!left.is_empty() && left.len() <= MAX_BLOCK);
        assert!(notes.is_sorted_by_key(|n| n.offset));
        let mut log = self.log.lock().unwrap();
        for n in notes {
            assert!((n.offset as usize) < left.len());
            let frame = transport.continuous_samples + i64::from(n.offset);
            log.push((frame, n.key, n.kind));
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        *self.drops.lock().unwrap() += 1;
    }
}

/// Turns the function into an effect or an instrument without memory.
struct Effect<F>(F);

impl<F: FnMut(&mut [f32], &mut [f32]) + Send> AudioProcessor for Effect<F> {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        (self.0)(left, right);
    }
}

fn effect(
    f: impl FnMut(&mut [f32], &mut [f32]) + Send + 'static,
) -> Option<Box<dyn AudioProcessor>> {
    Some(Box::new(Effect(f)))
}

/// Delays the signal, and says so.
struct Late {
    delay: DelayLine,
    frames: usize,
}

impl Late {
    fn new(frames: usize) -> Self {
        let delay = DelayLine::new();
        Self { delay, frames }
    }
}

impl AudioProcessor for Late {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.delay.process(self.frames, left, right);
    }

    fn latency(&self) -> u32 {
        self.frames as u32
    }
}

struct Variable(Arc<std::sync::atomic::AtomicUsize>, DelayLine);
impl AudioProcessor for Variable {
    fn latency(&self) -> u32 {
        self.0.load(std::sync::atomic::Ordering::Relaxed) as u32
    }
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        self.1.process(self.latency() as usize, l, r);
    }
}

const ON: bool = true;
const OFF: bool = false;

/// The track that most tests use.
const TRACK: TrackKey = 1;

struct Rig {
    renderer: Renderer,
    to_audio: Producer<Message>,
    garbage: Consumer<Garbage>,
    destinations: Destinations,
    live: Arc<LiveQueue>,
    playhead: Playhead,
    log: Log,
    drops: Arc<Mutex<usize>>,
    /// Frames rendered so far.
    frames: u64,
}

impl Rig {
    fn new(plan: Plan) -> Self {
        Self::with_rate(plan, RATE)
    }

    fn with_rate(plan: Plan, rate: f64) -> Self {
        Self::with_garbage(plan, rate, 64)
    }

    fn with_garbage(plan: Plan, rate: f64, capacity: usize) -> Self {
        let (to_audio, inbox) = RingBuffer::new(256);
        let (garbage_in, garbage) = RingBuffer::new(capacity);
        let live = Arc::new(LiveQueue::default());
        let keys: Vec<_> = plan.tracks.iter().map(|track| track.key).collect();
        let reader = LiveReader::new(live.clone());
        let renderer = Renderer::new(rate, Compiled::new(plan, rate), inbox, garbage_in, reader);
        let mut rig = Self {
            renderer,
            to_audio,
            garbage,
            live,
            destinations: Destinations::default(),
            playhead: Playhead::default(),
            log: Arc::default(),
            drops: Arc::default(),
            frames: 0,
        };
        for key in keys {
            let track = Track::new(key, rate, Arc::new(PeakMeter::default()));
            rig.send(Message::AddTrack(track));
        }
        rig.renderer.receive();
        rig
    }

    /// A rig with a recorder on the track with these notes.
    fn with_notes(notes: &[(Ticks, Ticks, u8)]) -> Self {
        let mut rig = Self::new(notes_plan(notes));
        rig.insert(0, Some(rig.recorder()));
        rig
    }

    fn recorder(&self) -> Box<dyn AudioProcessor> {
        Box::new(Recorder {
            log: self.log.clone(),
            drops: self.drops.clone(),
        })
    }

    fn insert(&mut self, slot: usize, processor: Option<Box<dyn AudioProcessor>>) {
        self.send(Message::Insert(TRACK, slot, processor));
    }

    fn listen(&mut self, tracks: &[TrackKey]) {
        self.destinations.change(&self.live, tracks);
        self.send(Message::LiveTracks(self.destinations.clone()));
    }

    fn send(&mut self, message: Message) {
        self.to_audio.push(message).ok().unwrap();
    }

    fn set_plan(&mut self, plan: Plan) {
        self.send(Message::Plan(Compiled::new(
            plan,
            self.renderer.sample_rate,
        )));
        self.renderer.receive();
        while self.garbage.pop().is_ok() {}
    }

    fn render(&mut self, output: &mut [f32], channels: usize) {
        let now = (self.frames as f64 * 1e9 / self.renderer.sample_rate).round() as u64;
        let timing = Timing {
            now,
            heard_at: now,
            deadline: super::now() + Duration::from_secs(30),
        };
        self.renderer
            .render(output, channels, timing, &self.playhead);
        self.frames += (output.len() / channels) as u64;
    }

    /// Renders `frames` through callbacks of `callback` frames each.
    fn run(&mut self, frames: usize, callback: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        for chunk in out.chunks_mut(callback * 2) {
            self.render(chunk, 2);
        }
        out
    }

    /// The left channel.
    fn run_left(&mut self, frames: usize, callback: usize) -> Vec<f32> {
        self.run(frames, callback).into_iter().step_by(2).collect()
    }

    fn take_events(&self) -> Vec<(i64, u8, NoteKind)> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }

    /// The notes only, as frame, key and whether it was pressed.
    fn take_log(&self) -> Vec<(i64, u8, bool)> {
        (self.take_events().into_iter())
            .filter_map(|(frame, key, kind)| match kind {
                NoteKind::On { .. } => Some((frame, key, ON)),
                NoteKind::Off => Some((frame, key, OFF)),
                _ => None,
            })
            .collect()
    }

    fn play_live(&mut self, kind: NoteKind, key: u8) {
        let now = (self.frames as f64 * 1e9 / self.renderer.sample_rate).round() as u64;
        assert!(self.live.push(now, kind, key));
    }
}

fn plan(bpm: f64, tracks: Vec<PlanTrack>) -> Plan {
    Plan {
        tempo: Bpm::new(bpm).unwrap().into(),
        tracks,
        ..Plan::default()
    }
}

fn notes(notes: &[(Ticks, Ticks, u8)]) -> Arc<[PlanNote]> {
    PlanNote::sorted(notes.iter().map(|&(start, end, key)| PlanNote {
        start,
        end,
        key,
        velocity: 1.0,
    }))
}

fn instrument(list: &[(Ticks, Ticks, u8)]) -> PlanTrack {
    PlanTrack {
        key: TRACK,
        is_instrument: true,
        notes: notes(list),
        ..PlanTrack::default()
    }
}

fn notes_plan(list: &[(Ticks, Ticks, u8)]) -> Plan {
    plan(125.0, vec![instrument(list)])
}

fn clip(start: Ticks, end: Ticks, samples: &Arc<[f32]>) -> PlanClip {
    PlanClip {
        reversed: false,
        start,
        end,
        samples: samples.clone(),
        first_frame: 0,
        gain: 1.0,
        fade_in: Fade::default(),
        fade_out: Fade::default(),
    }
}

fn audio(key: TrackKey, clips: Vec<PlanClip>) -> PlanTrack {
    PlanTrack {
        key,
        clips: clips.into(),
        ..PlanTrack::default()
    }
}

/// A single full sample, and then silence.
fn impulse(frames: usize) -> Arc<[f32]> {
    let mut samples = vec![0.0; frames * 2];
    (samples[0], samples[1]) = (0.5, 0.5);
    samples.into()
}

fn sounding(audio: &[f32]) -> Vec<usize> {
    let loud = |(i, s): (usize, &f32)| (s.abs() > 1e-6).then_some(i);
    audio.iter().enumerate().filter_map(loud).collect()
}

/// The largest step from one sample to the next.
fn steepest(audio: &[f32]) -> f32 {
    let steps = audio.windows(2).map(|w| (w[0] - w[1]).abs());
    steps.fold(0.0, f32::max)
}

// ---- notes ---------------------------------------------------------------

#[test]
fn processors_see_the_callback_size_even_in_a_short_last_block() {
    struct Probe(f32);

    impl AudioProcessor for Probe {
        fn begin_callback(&mut self, frames: usize) {
            self.0 = frames as f32 / 2048.0;
        }

        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            for sample in left {
                *sample += self.0;
            }
        }
    }

    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(0, Some(Box::new(Probe(0.0))));
    rig.insert(1, Some(Box::new(Probe(0.0))));
    rig.run(512, 512);
    for frames in [MAX_BLOCK + 1, 32] {
        let out = rig.run_left(frames, frames);
        assert!(out.iter().all(|s| *s == frames as f32 / 1024.0));
    }
}

#[test]
fn preview_begins_once_before_all_blocks_of_each_callback() {
    struct Probe(usize, Arc<Mutex<Vec<usize>>>);
    impl AudioProcessor for Probe {
        fn begin_callback(&mut self, frames: usize) {
            assert_eq!(self.0, 0);
            self.1.lock().unwrap().push(frames);
            self.0 = frames;
        }
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            assert!(self.0 >= left.len());
            self.0 -= left.len();
            left.fill(0.25);
        }
    }
    let mut rig = Rig::new(notes_plan(&[]));
    let calls = Arc::new(Mutex::new(Vec::new()));
    rig.send(Message::Preview(Some(Box::new(Probe(0, calls.clone())))));
    for frames in [MAX_BLOCK + 1, 32] {
        assert_eq!(rig.run_left(frames, frames), vec![0.25; frames]);
    }
    assert_eq!(*calls.lock().unwrap(), [MAX_BLOCK + 1, 32]);
}

#[test]
fn notes_are_sample_accurate_for_any_buffer_size() {
    let beat = FRAMES_PER_BEAT as i64;
    for callback in [1, 37, 128, 512, 2_048, 5_000] {
        let mut rig = Rig::with_notes(&[(BEAT, 2 * BEAT, 60), (2 * BEAT, 3 * BEAT, 60)]);
        rig.send(Message::Play);
        rig.run(4 * FRAMES_PER_BEAT, callback);
        assert_eq!(
            rig.take_log(),
            [
                (beat, 60, ON),
                (2 * beat, 60, OFF),
                (2 * beat, 60, ON),
                (3 * beat, 60, OFF),
            ],
            "callback size {callback}"
        );
    }
}

#[test]
fn notes_and_clips_fall_on_the_same_frame_at_any_rate_and_tempo() {
    for rate in [44_100.0, 48_000.0] {
        for bpm in [120.0, 97.3, 133.0] {
            for callback in [1, 64, 333, 2_048] {
                // An odd place and a minute later, where rounding errors add up.
                let starts = [7 * BEAT / 3 + 1, 60 * BEAT + 11];
                let mut track = instrument(&starts.map(|start| (start, start + BEAT, 60)));
                let samples = impulse(100);
                track.clips = starts
                    .map(|start| clip(start, start + BEAT, &samples))
                    .into();
                let mut rig = Rig::with_rate(plan(bpm, vec![track]), rate);
                rig.insert(0, Some(rig.recorder()));
                rig.send(Message::Play);
                let per_tick = Bpm::new(bpm).unwrap().samples_per_tick(rate);
                let frames = (62.0 * BEAT as f64 * per_tick) as usize;
                // The smallest callbacks only for a part, they take long.
                let frames = if callback == 1 { 200_000 } else { frames };
                let out = rig.run_left(frames, callback);
                let due: Vec<_> = starts
                    .map(|start| (start as f64 * per_tick + FRAME_EPSILON) as usize)
                    .into_iter()
                    .filter(|frame| *frame < frames)
                    .collect();
                assert_eq!(sounding(&out), due, "{bpm} bpm, {rate} Hz, {callback}");
                let ons: Vec<_> = (rig.take_log().iter())
                    .filter(|event| event.2)
                    .map(|event| event.0 as usize)
                    .collect();
                assert_eq!(ons, due);
            }
        }
    }
}

#[test]
fn loop_repeats_without_losing_or_doubling_notes() {
    // The loop ends between callback boundaries.
    let loop_end = BEAT + 7 * T;
    let mut rig = Rig::with_notes(&[(0, 100 * T, 60), (BEAT, 2 * BEAT, 62)]);
    rig.send(Message::Loop(Some((0, loop_end))));
    rig.send(Message::Play);
    let laps = 10;
    let lap_frames = loop_end * FRAMES_PER_BEAT as i64 / BEAT;
    rig.run(laps * lap_frames as usize - 100, 333);

    let log = rig.take_log();
    let count = |key, on| log.iter().filter(|e| (e.1, e.2) == (key, on)).count();
    assert_eq!((count(60, true), count(60, false)), (laps, laps));
    // Key 62 outlasts the loop and must be released as each lap ends.
    let releases: Vec<_> = log
        .iter()
        .filter_map(|&(frame, key, on)| (key == 62 && !on).then_some(frame))
        .collect();
    let expected: Vec<_> = (1..laps as i64).map(|lap| lap * lap_frames).collect();
    assert_eq!(releases, expected);
    assert_eq!(rig.renderer.run.pass, laps as u32 - 1);
}

#[test]
fn stop_releases_held_notes_and_seek_restarts_them() {
    let mut rig = Rig::with_notes(&[(0, 100 * BEAT, 60)]);
    rig.send(Message::Play);
    rig.run(1_000, 256);
    rig.send(Message::Stop(0));
    rig.run(2_000, 256);
    let log = rig.take_log();
    assert_eq!((log[0].2, log[1].2, log.len()), (true, false, 2));

    rig.send(Message::Seek(0));
    rig.send(Message::Play);
    rig.run(1_000, 256);
    rig.send(Message::Seek(50 * BEAT));
    rig.run(1_000, 256);
    let log = rig.take_log();
    assert_eq!(
        log.iter().map(|event| event.2).collect::<Vec<_>>(),
        [true, false, true]
    );
    assert_eq!(log[1].0, log[2].0);
}

#[test]
fn stop_stays_where_it_was_pressed() {
    let mut rig = Rig::with_notes(&[]);
    rig.send(Message::Play);
    rig.run(1_000, 250);
    let pressed_at = rig.renderer.position();
    rig.send(Message::Stop(0));
    rig.run(1_000, 250);
    assert_eq!(rig.renderer.state, State::Stopped);
    assert_eq!(rig.renderer.position(), pressed_at);
}

#[test]
fn stopping_right_before_a_note_does_not_lose_it() {
    // The note is due on the first frame after the stop.
    let note = 20 * BEAT;
    let mut track = instrument(&[(note, note + BEAT, 60)]);
    track.key = TRACK;
    let mut rig = Rig::new(plan(120.0, vec![track]));
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Play);
    rig.run(1_875 * 256, 256);
    assert_eq!(rig.take_log(), []);
    rig.send(Message::Stop(0));
    rig.run(1_000, 1);
    rig.send(Message::Play);
    rig.run(256, 256);
    assert_eq!(rig.take_log().len(), 1);
}

#[test]
fn a_dense_chord_never_leaves_a_stuck_note() {
    let all_keys: Vec<_> = (0..128).map(|k| (0, 10 * T, k)).collect();
    let mut rig = Rig::with_notes(&all_keys);
    rig.send(Message::Play);
    rig.run(4_096, 512);
    let log = rig.take_log();
    assert_eq!(log.iter().filter(|e| e.2).count(), 128);
    assert_eq!(log.iter().filter(|e| !e.2).count(), 128);
}

#[test]
fn overlapping_strikes_release_the_key_before_retriggering_it() {
    let mut rig = Rig::with_notes(&[(0, 30 * T, 64), (10 * T, 40 * T, 64)]);
    rig.send(Message::Play);
    rig.run(1_024, 512);
    let expected = [(0, 64, ON), (240, 64, OFF), (240, 64, ON), (960, 64, OFF)];
    assert_eq!(rig.take_log(), expected);
}

#[test]
fn a_note_that_is_over_within_a_frame_is_released() {
    for callback in [1, 64, 512] {
        // A tick takes 0.6 frames, so the first note has no frame of its own.
        let short = [(10, 11, 60), (500, 600, 61)];
        let tempo = 400.0 * 960.0 / BEAT as f64;
        let mut rig = Rig::with_rate(plan(tempo, vec![instrument(&short)]), 4_000.0);
        rig.insert(0, Some(rig.recorder()));
        rig.send(Message::Play);
        rig.run(1_000, callback);
        let log: Vec<_> = (rig.take_log().iter()).map(|e| (e.1, e.2)).collect();
        assert_eq!(log, [(60, ON), (60, OFF), (61, ON), (61, OFF)]);
    }
}

#[test]
fn controllers_arrive_on_time_and_are_caught_up_with_after_a_jump() {
    let control = |tick, controller, value| PlanControl {
        tick,
        kind: NoteKind::Control { controller, value },
    };
    let mut track = instrument(&[(20 * T, BEAT, 60)]);
    track.controls = [
        control(0, 1, 0.5),
        control(10 * T, 64, 1.0),
        control(20 * T, 1, 0.75),
        PlanControl {
            tick: 30 * T,
            kind: NoteKind::PitchBend(-0.5),
        },
        control(40 * T, 64, 0.0),
    ]
    .into();
    let mut rig = Rig::new(plan(125.0, vec![track]));
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Play);
    rig.run(41 * 24, 100);
    let cc = |controller, value| NoteKind::Control { controller, value };
    assert_eq!(
        rig.take_events(),
        [
            (0, 0, cc(1, 0.5)),
            (240, 0, cc(64, 1.0)),
            // Before the note that it is for.
            (480, 0, cc(1, 0.75)),
            (480, 60, NoteKind::On { velocity: 1.0 }),
            (720, 0, NoteKind::PitchBend(-0.5)),
            (960, 0, cc(64, 0.0)),
        ]
    );
    // In the middle: the pedal is down there, and the wheel was let go.
    rig.send(Message::Seek(15 * T));
    rig.run(64, 64);
    let start = 41 * 24;
    assert_eq!(
        rig.take_events(),
        [
            (start, 60, NoteKind::Off),
            (start, 0, NoteKind::PitchBend(0.0)),
            (start, 0, cc(64, 1.0)),
            (start, 0, cc(1, 0.5)),
        ]
    );
    // Stopping lifts the pedal.
    rig.send(Message::Stop(0));
    rig.run(64, 64);
    assert_eq!(rig.take_events(), [(start + 64, 0, cc(64, 0.0))]);
}

// ---- changing the plan -----------------------------------------------------

#[test]
fn a_new_plan_keeps_notes_that_go_on_and_ends_those_that_are_gone() {
    let mut rig = Rig::with_notes(&[(0, 9 * BEAT, 60), (0, 9 * BEAT, 61), (0, 9 * BEAT, 62)]);
    rig.send(Message::Play);
    rig.run(480, 480);
    // One is shorter, one is gone, one was moved away, and one was added where
    // playback is already.
    rig.set_plan(notes_plan(&[
        (0, BEAT, 60),
        (2 * BEAT, 3 * BEAT, 62),
        (10 * T, 9 * BEAT, 63),
    ]));
    rig.run(2 * FRAMES_PER_BEAT, 480);
    let beat = FRAMES_PER_BEAT as i64;
    assert_eq!(
        rig.take_log(),
        [
            (0, 60, ON),
            (0, 61, ON),
            (0, 62, ON),
            (480, 61, OFF),
            (480, 62, OFF),
            (beat, 60, OFF),
            (2 * beat, 62, ON),
        ]
    );
}

fn take(id: u128, start: Ticks, end: Ticks) -> crate::PlanTake {
    use moss_project_model::{Choice, TakeId};
    crate::PlanTake {
        choice: Choice::Take(TakeId::from_raw(id)),
        is_live: true,
        start,
        end,
    }
}

#[test]
fn choosing_a_later_take_or_moving_a_folder_leaves_the_pedal_down() {
    let pedal = PlanControl {
        tick: 0,
        kind: PEDAL,
    };
    let song_of = |key, controls: &[_], first, later| {
        let mut track = instrument(&[(0, T, key)]);
        track.performance = [first, later].into();
        track.controls = controls.into();
        plan(125., vec![track])
    };
    let song = |first, later| song_of(60, &[pedal], first, later);
    let here = take(1, 0, BEAT);
    let later = take(2, BEAT, 2 * BEAT);
    let mut rig = fx_rig(song(here, later));
    rig.send(Message::Play);
    rig.run(480, 120);
    assert_eq!(rig.take_log(), [(0, 60, ON), (24, 60, OFF)]);
    let changed = take(3, BEAT, 2 * BEAT);
    rig.set_plan(song(here, changed));
    rig.run(120, 120);
    assert!(rig.take_events().is_empty());
    rig.set_plan(song(take(1, 2 * BEAT, 3 * BEAT), changed));
    rig.run(120, 120);
    assert!(rig.take_events().is_empty());
    // A split leaves a new region here.
    rig.set_plan(song(take(1, 0, 1), take(1, 1, BEAT)));
    rig.run(120, 120);
    assert!(rig.take_events().is_empty());
    // A take that was punched in later has the same music up to there.
    rig.set_plan(song(take(4, 0, BEAT), changed));
    rig.run(120, 120);
    assert!(rig.take_events().is_empty());
    rig.set_plan(song_of(62, &[pedal], take(5, 0, BEAT), changed));
    rig.run(120, 120);
    assert_eq!(rig.take_events(), [(960, 0, PEDAL_UP), (960, 0, PEDAL)]);
    // The pedal is deleted while it is down, and the next take never had one.
    rig.set_plan(song_of(62, &[], take(5, 0, BEAT), changed));
    rig.run(120, 120);
    rig.set_plan(song_of(62, &[], take(6, 0, BEAT), changed));
    rig.run(120, 120);
    assert_eq!(rig.take_events(), [(1_200, 0, PEDAL_UP)]);
}

#[test]
fn a_note_goes_on_when_the_other_half_of_its_split_region_has_another_take() {
    let song = |left: u128, notes: &[_]| {
        let mut track = instrument(notes);
        track.performance = [take(left, 0, BEAT), take(1, BEAT, 4 * BEAT)].into();
        plan(125., vec![track])
    };
    // With the same take in both halves, it is one long note.
    let joined = song(1, &[(0, 4 * BEAT, 60)]);
    let mut rig = fx_rig(song(2, &[(0, T, 62), (BEAT, 4 * BEAT, 60)]));
    rig.send(Message::Play);
    rig.run(FRAMES_PER_BEAT + 480, 480);
    let beat = FRAMES_PER_BEAT as i64;
    assert_eq!(rig.take_log(), [(0, 62, ON), (24, 62, OFF), (beat, 60, ON)]);
    rig.set_plan(joined.clone());
    rig.run(480, 480);
    rig.set_plan(song(2, &[(0, T, 62), (BEAT, 4 * BEAT, 60)]));
    rig.run(480, 480);
    rig.set_plan(joined);
    rig.run(480, 480);
    // The other take has the same note, but a shorter one.
    rig.set_plan(song(2, &[(0, T, 60), (BEAT, 4 * BEAT, 60)]));
    rig.run(480, 480);
    assert!(rig.take_log().is_empty());
    rig.run(3 * FRAMES_PER_BEAT, 480);
    assert_eq!(rig.take_log(), [(4 * beat, 60, OFF)]);
}

#[test]
fn a_take_that_is_gone_leaves_no_pedal_behind() {
    let song = |takes: &[crate::PlanTake], is_there: bool| {
        let notes: &[_] = if is_there { &[(0, BEAT, 60)] } else { &[] };
        let mut track = instrument(notes);
        track.performance = takes.into();
        let pedal = PlanControl {
            tick: 0,
            kind: PEDAL,
        };
        track.controls = is_there.then_some(pedal).into_iter().collect();
        plan(125., vec![track])
    };
    let after = |next| {
        let mut rig = fx_rig(song(&[take(2, 0, BEAT)], true));
        rig.send(Message::Play);
        rig.run(480, 120);
        assert_eq!(rig.take_events().len(), 2);
        rig.set_plan(next);
        rig.run(120, 120);
        rig.take_events()
    };
    let released = [(480, 60, NoteKind::Off), (480, 0, PEDAL_UP)];
    // The region was deleted, or plays another take somewhere else.
    assert_eq!(after(song(&[], false)), released);
    let elsewhere = take(1, BEAT, 2 * BEAT);
    assert_eq!(after(song(&[elsewhere], false)), released);
    // It is the same take, and plays from a file again.
    let pinned = crate::PlanTake {
        is_live: false,
        ..take(2, 0, BEAT)
    };
    assert_eq!(after(song(&[pinned], false)), released);
    // Flattened or split, it goes on as it was.
    assert_eq!(after(song(&[], true)), []);
    let parts = [take(2, 0, T), take(2, T, BEAT)];
    assert_eq!(after(song(&parts, true)), []);
}

#[test]
fn a_take_that_is_gone_strikes_no_older_note_again() {
    let song = |takes: &[crate::PlanTake], notes: &[_]| {
        let mut track = instrument(notes);
        track.performance = takes.into();
        plan(125., vec![track])
    };
    // The short note of the take has cut off the long one of another region.
    let notes = [(0, T, 60), (T, 2 * T, 60)];
    let mut rig = fx_rig(song(&[take(1, T, BEAT)], &notes));
    rig.send(Message::Play);
    rig.run(480, 120);
    assert_eq!(
        rig.take_log(),
        [(0, 60, ON), (24, 60, OFF), (24, 60, ON), (48, 60, OFF)]
    );
    rig.set_plan(song(&[], &[(0, BEAT, 60)]));
    rig.run(480, 120);
    assert_eq!(rig.take_events(), []);
}

#[test]
fn another_take_is_picked_up_in_the_middle() {
    let wheel = |value| NoteKind::Control {
        controller: 1,
        value,
    };
    let play = |performance, is_one_shot| {
        let mut old = instrument(&[(0, BEAT, 60), (0, BEAT, 62)]);
        old.performance = [take(1, 0, BEAT)].into();
        old.is_one_shot = is_one_shot;
        old.controls = [PEDAL, wheel(1.), NoteKind::PitchBend(-0.5)]
            .map(|kind| PlanControl { tick: 0, kind })
            .into();
        let mut rig = Rig::new(plan(125., vec![old]));
        rig.insert(0, Some(rig.recorder()));
        rig.listen(&[TRACK]);
        rig.send(Message::Play);
        rig.play_live(HIT, 67);
        rig.run(480, 120);
        assert!(matches!(
            rig.take_log().as_slice(),
            [(0, 60, ON), (0, 62, ON), (_, 67, ON)]
        ));

        let mut new = instrument(&[(0, BEAT, 60), (T, BEAT, 62), (T, BEAT, 64), (T, BEAT, 67)]);
        new.performance = [take(performance, 0, BEAT)].into();
        new.is_one_shot = is_one_shot;
        new.controls = [PlanControl {
            tick: T,
            kind: NoteKind::PitchBend(0.25),
        }]
        .into();
        rig.set_plan(plan(125., vec![new]));
        rig.run(120, 120);
        rig.take_events()
    };
    let strike = NoteKind::On { velocity: 1. };
    assert_eq!(
        play(2, false),
        [
            (480, 62, NoteKind::Off),
            (480, 0, PEDAL_UP),
            (480, 0, NoteKind::PitchBend(0.25)),
            (480, 0, wheel(0.)),
            (480, 62, strike),
            (480, 64, strike),
        ]
    );
    assert_eq!(play(1, false), [(480, 62, NoteKind::Off)]);
    // A drum hit is not struck late, but it must not keep the wheel of the old take.
    assert_eq!(
        play(2, true),
        [
            (480, 62, NoteKind::Off),
            (480, 0, PEDAL_UP),
            (480, 0, NoteKind::PitchBend(0.25)),
            (480, 0, wheel(0.)),
        ]
    );
}

#[test]
fn another_take_lets_go_of_the_old_pedal_and_shares_a_key_that_is_played() {
    let song = |performance, key, end| {
        let mut track = instrument(&[(0, end, key)]);
        track.performance = [take(performance, 0, BEAT)].into();
        track.controls = [PlanControl {
            tick: 0,
            kind: PEDAL,
        }]
        .into();
        plan(125., vec![track])
    };
    let mut rig = Rig::new(song(1, 60, BEAT));
    rig.insert(0, Some(rig.recorder()));
    rig.listen(&[TRACK]);
    rig.send(Message::Play);
    rig.play_live(HIT, 67);
    rig.run(480, 120);
    rig.take_events();
    rig.set_plan(song(2, 67, 90 * T));
    rig.run(480, 480);
    assert_eq!(
        rig.take_events(),
        [
            (480, 60, NoteKind::Off),
            (480, 0, PEDAL_UP),
            (480, 0, PEDAL),
        ]
    );
    // The player lets go, and the take still holds the key.
    rig.play_live(NoteKind::Off, 67);
    rig.run(1_440, 120);
    assert_eq!(rig.take_events(), [(90 * 24, 67, NoteKind::Off)]);
}

#[test]
fn a_new_plan_does_not_disturb_a_track_that_stays_the_same() {
    let sine: Arc<[f32]> = (0..200_000)
        .map(|i| ((i / 2) as f32 * 0.05).sin() * 0.5)
        .collect();
    let song = |other: &[(Ticks, Ticks, u8)]| {
        let mut track = instrument(other);
        track.key = 2;
        let held = instrument(&[(0, 2 * BEAT, 69)]);
        let clips = audio(3, vec![clip(0, 4 * BEAT, &sine)]);
        plan(125.0, vec![held, track, clips])
    };
    let run = |changes: bool| {
        let mut rig = Rig::new(song(&[]));
        rig.insert(0, Some(Box::new(TestSynth::new(RATE))));
        rig.send(Message::Play);
        let mut out = Vec::new();
        for n in 0..100 {
            if changes {
                rig.set_plan(song(&[(0, n * T, 50)]));
            }
            out.extend(rig.run(480, 480));
        }
        out
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn a_changed_clip_crossfades() {
    let ones: Arc<[f32]> = [0.5; 100_000].into();
    let song = |gain: f32, end: Ticks| {
        let mut clip = clip(0, end, &ones);
        clip.gain = gain;
        plan(125.0, vec![audio(1, vec![clip])])
    };
    let mut rig = Rig::new(song(1.0, 4 * BEAT));
    rig.send(Message::Play);
    let mut out = rig.run_left(1_000, 100);
    for change in [
        song(0.2, 4 * BEAT),
        // Gone, and back again.
        plan(125.0, vec![audio(1, vec![])]),
        song(1.0, 4 * BEAT),
        // Cut right here.
        song(1.0, 60 * T),
        // The whole track is gone.
        plan(125.0, vec![]),
    ] {
        rig.set_plan(change);
        out.extend(rig.run_left(1_000, 100));
    }
    assert!(steepest(&out[1..]) < 0.01, "{}", steepest(&out[1..]));
    assert_eq!(
        (out[500], out[1_500], out[2_500], out[3_500]),
        (0.5, 0.1, 0.0, 0.5)
    );
}

#[test]
fn a_new_tempo_keeps_the_position_and_does_not_click() {
    let ones: Arc<[f32]> = [0.5; 200_000].into();
    let song = |bpm| plan(bpm, vec![audio(1, vec![clip(0, 9 * BEAT, &ones)])]);
    let mut rig = Rig::new(song(125.0));
    rig.send(Message::Play);
    let mut out = rig.run_left(10_000, 100);
    let before = rig.renderer.position();
    rig.set_plan(song(90.0));
    assert_eq!(rig.renderer.position(), before);
    out.extend(rig.run_left(10_000, 100));
    assert!(steepest(&out[1..]) < 0.01);
    assert!(out[1..].iter().all(|s| (s - 0.5).abs() < 1e-5));
}

#[test]
fn a_removed_track_fades_out_and_returns_its_processors() {
    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(
        0,
        effect(|l, r| {
            l.fill(0.5);
            r.fill(0.5);
        }),
    );
    rig.insert(1, Some(rig.recorder()));
    let mut out = rig.run_left(1_000, 100);
    rig.set_plan(plan(125.0, vec![]));
    rig.send(Message::RemoveTrack(TRACK));
    // It comes back at once, for example with undo. That is a new one.
    rig.set_plan(notes_plan(&[]));
    rig.send(Message::AddTrack(Track::new(TRACK, RATE, Arc::default())));
    out.extend(rig.run_left(2_000, 100));
    assert!(steepest(&out[1..]) < 0.01);
    assert_eq!((out[999], out[2_999]), (0.5, 0.0));
    let Ok(Garbage::Track(track)) = rig.garbage.pop() else {
        panic!("the track did not come back");
    };
    assert_eq!(track.into_processors().count(), 2);
    assert_eq!(rig.renderer.tracks.len(), 1);
}

// ---- clips -----------------------------------------------------------------

#[test]
fn clips_keep_their_length_and_do_not_click_when_playback_jumps() {
    let sine: Arc<[f32]> = (0..400_000)
        .map(|i| ((i / 2) as f32 * 0.02).sin() * 0.9)
        .collect();
    for (bpm, callback) in [(125.0, 64), (97.3, 333)] {
        let mut rig = Rig::new(plan(bpm, vec![audio(1, vec![clip(0, 99 * BEAT, &sine)])]));
        rig.send(Message::Loop(Some((BEAT, 2 * BEAT))));
        rig.send(Message::Play);
        let mut out = rig.run_left(100_000, callback);
        for message in [
            Message::Seek(3 * BEAT),
            Message::Stop(0),
            Message::Play,
            Message::Seek(BEAT / 2),
        ] {
            rig.send(message);
            out.extend(rig.run_left(1_000, callback));
        }
        // A sine of this pitch moves by 0.018 at most. A jump adds a bit.
        assert!(steepest(&out) < 0.03, "{}", steepest(&out));
    }
    // Without a jump it is the same samples one to one.
    let mut rig = Rig::new(plan(97.3, vec![audio(1, vec![clip(0, 99 * BEAT, &sine)])]));
    rig.send(Message::Play);
    let out = rig.run_left(250_000, 2_048);
    assert!((out.iter().zip(sine.chunks(2))).all(|(out, frame)| *out == frame[0]));
    assert!(out[200_000..].iter().all(|s| *s == 0.0));
}

#[test]
fn a_clip_at_the_start_of_the_cycle_keeps_its_attack_in_each_lap() {
    let click = impulse(48_000);
    let mut rig = Rig::new(plan(
        133.0,
        vec![audio(1, vec![clip(BEAT, 2 * BEAT, &click)])],
    ));
    rig.send(Message::Loop(Some((BEAT, 2 * BEAT))));
    rig.send(Message::Seek(BEAT));
    rig.send(Message::Play);
    let out = rig.run_left(200_000, 256);
    let per_lap = RATE * 60.0 / 133.0;
    let hits = sounding(&out);
    assert_eq!(hits.len(), (200_000.0 / per_lap).ceil() as usize);
    for (lap, hit) in hits.iter().enumerate() {
        assert_eq!(out[*hit], 0.5);
        assert!((*hit as f64 - lap as f64 * per_lap).abs() <= 1.0, "{hit}");
    }
}

#[test]
fn a_clip_that_starts_where_playback_jumps_or_stops_is_not_heard() {
    let click = impulse(1_000);
    let clips = vec![
        clip(BEAT, 2 * BEAT, &click),
        clip(2 * BEAT, 3 * BEAT, &click),
    ];
    let mut rig = Rig::new(plan(125.0, vec![audio(1, clips)]));
    rig.send(Message::Loop(Some((BEAT, 2 * BEAT))));
    rig.send(Message::Seek(BEAT));
    rig.send(Message::Play);
    let out = rig.run_left(3 * FRAMES_PER_BEAT, FRAMES_PER_BEAT);
    assert_eq!(sounding(&out), [0, 1, 2].map(|lap| lap * FRAMES_PER_BEAT));
    rig.send(Message::Stop(0));
    assert_eq!(sounding(&rig.run_left(1_000, 100)), []);
}

// ---- several tracks ----------------------------------------------------------

#[test]
fn tracks_with_different_latencies_line_up_and_the_playhead_knows() {
    let click = impulse(10);
    let mut tracks = vec![instrument(&[(BEAT, 2 * BEAT, 60)])];
    tracks.extend((2..6).map(|key| audio(key, vec![clip(BEAT, 2 * BEAT, &click)])));
    // The instrument answers with a click of its own, through a late effect. A file
    // on the same track has to wait for the instrument too.
    tracks[0].clips = [clip(BEAT, 2 * BEAT, &click)].into();
    // Each with a level of its own, so that the sum tells which ones are in it.
    let gains = [0.5, 0.0625, 0.03125, 0.015625, 0.0078125];
    for (track, gain) in tracks.iter_mut().zip(gains) {
        track.gain = gain;
    }
    struct Clicker(u32);
    impl AudioProcessor for Clicker {
        fn process(
            &mut self,
            _: &Transport,
            notes: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            right: &mut [f32],
        ) {
            left.fill(0.0);
            right.fill(0.0);
            if let Some(on) = notes.iter().find(|n| n.kind != NoteKind::Off) {
                // Late by the latency. The block is long enough.
                left[(on.offset + self.0) as usize] = 0.25;
            }
        }
        fn latency(&self) -> u32 {
            self.0
        }
    }
    let mut rig = Rig::new(plan(125.0, tracks));
    rig.send(Message::Metronome(true));
    rig.insert(0, Some(Box::new(Clicker(5))));
    rig.insert(3, Some(Box::new(Late::new(700))));
    for (key, latency) in [(2, 0), (3, 1), (4, 64)] {
        rig.send(Message::Insert(key, 1, Some(Box::new(Late::new(latency)))));
        rig.send(Message::Insert(key, 2, Some(Box::new(Late::new(latency)))));
    }
    rig.run(1_000, 500);
    rig.send(Message::Play);
    let out = rig.run_left(2 * FRAMES_PER_BEAT, 480);
    let at = FRAMES_PER_BEAT + 705;
    // Everything is exactly there: the clips, the note, and the metronome.
    let expected = gains.iter().sum::<f32>() * 0.5 + gains[0] * 0.25 + 0.25;
    assert_eq!(out[at - 1], 0.0);
    assert!((out[at] - expected).abs() < 1e-6, "{} {expected}", out[at]);
    assert_eq!(rig.renderer.latency(), 705);

    // When that frame leaves the sound card, the playhead is at the beat.
    let nanos = ((1_000 + at) as f64 / RATE * 1e9) as u64 + 100;
    let heard = rig.playhead.at(nanos).unwrap();
    assert!((heard.tick - BEAT as f64).abs() < 0.01, "{heard:?}");
}

#[test]
fn an_instrument_on_an_audio_track_is_not_waited_for() {
    let click = clip(BEAT, 2 * BEAT, &impulse(100));
    let mut rig = Rig::new(plan(125.0, vec![audio(TRACK, vec![click])]));
    // The slot is not used there.
    rig.insert(0, Some(Box::new(Late::new(500))));
    rig.send(Message::Play);
    let out = rig.run_left(FRAMES_PER_BEAT + 1_000, 512);
    assert_eq!(rig.renderer.latency(), 0);
    assert_eq!(sounding(&out), [FRAMES_PER_BEAT]);
}

#[test]
fn a_latency_that_changes_moves_the_others_without_a_click() {
    struct Changing(Arc<std::sync::atomic::AtomicU32>);
    impl AudioProcessor for Changing {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
        }
        fn latency(&self) -> u32 {
            self.0.load(std::sync::atomic::Ordering::Relaxed)
        }
    }
    let ones: Arc<[f32]> = [0.5; 200_000].into();
    let latency = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let mut rig = Rig::new(plan(
        125.0,
        vec![audio(1, vec![]), audio(2, vec![clip(0, 9 * BEAT, &ones)])],
    ));
    rig.insert(1, Some(Box::new(Changing(latency.clone()))));
    rig.send(Message::Play);
    let mut out = rig.run_left(4_800, 480);
    for new in [100, 2_000, 50, u32::MAX, 0] {
        latency.store(new, std::sync::atomic::Ordering::Relaxed);
        out.extend(rig.run_left(4_800, 480));
        assert_eq!(rig.renderer.latency(), (new as usize).min(MAX_LATENCY));
    }
    assert!(steepest(&out[1..]) < 0.3, "{}", steepest(&out[1..]));
    assert_eq!(out.last(), Some(&0.5));
}

#[test]
fn volume_pan_and_mute_glide_and_the_meters_follow() {
    let ones: Arc<[f32]> = [0.5; 400_000].into();
    let song = |gain: f32, pan_to: f32, muted: bool, master: f32| {
        let mut track = audio(1, vec![clip(0, 99 * BEAT, &ones)]);
        (track.gain, track.pan, track.muted) = (gain, pan_to, muted);
        let mut song = plan(125.0, vec![track]);
        song.master_gain = master;
        song
    };
    let mut rig = Rig::new(song(1.0, 0.0, false, 1.0));
    let meter = Arc::new(PeakMeter::default());
    rig.set_plan(plan(125.0, vec![]));
    rig.send(Message::RemoveTrack(1));
    rig.run(2_000, 100);
    rig.set_plan(song(1.0, 0.0, false, 1.0));
    rig.send(Message::AddTrack(Track::new(1, RATE, meter.clone())));
    rig.send(Message::Play);
    let mut out = rig.run(2_000, 100);
    let mut levels = vec![meter.take()];
    for plan in [
        song(0.5, 0.0, false, 1.0),
        song(0.5, -1.0, false, 1.0),
        song(0.5, 1.0, true, 1.0),
        song(1.0, 0.0, false, 0.5),
    ] {
        rig.set_plan(plan);
        out.extend(rig.run(2_000, 100));
        meter.take();
        rig.run(100, 100);
        levels.push(meter.take());
    }
    for channel in 0..2 {
        let channel: Vec<_> = out.iter().skip(channel).step_by(2).copied().collect();
        // Over 15 ms. The very first sample is the attack of the clip.
        assert!(
            steepest(&channel[1..]) < 0.002,
            "{}",
            steepest(&channel[1..])
        );
    }
    let half_left = 0.25 * std::f32::consts::SQRT_2;
    let expected = [
        [0.5, 0.5],
        [0.25, 0.25],
        [half_left, 0.0],
        [0.0, 0.0],
        [0.5, 0.5],
    ];
    for (level, expected) in levels.iter().zip(expected) {
        assert!((level[0] - expected[0]).abs() < 1e-5, "{levels:?}");
        assert!((level[1] - expected[1]).abs() < 1e-5, "{levels:?}");
    }
    rig.renderer.take_peaks();
    rig.run(100, 100);
    assert_eq!(rig.renderer.take_peaks(), [0.25, 0.25]);
}

#[test]
fn a_bypassed_effect_is_passed_by_without_a_click() {
    let ones: Arc<[f32]> = [0.25; 200_000].into();
    let mut rig = Rig::new(plan(125.0, vec![audio(1, vec![clip(0, 99 * BEAT, &ones)])]));
    rig.send(Message::Play);
    let mut out = rig.run_left(1_000, 100);
    rig.insert(1, effect(|l, _| l.iter_mut().for_each(|s| *s *= 3.0)));
    out.extend(rig.run_left(1_000, 100));
    assert_eq!(out[1_999], 0.75);
    rig.send(Message::Bypass(1, 1, true));
    out.extend(rig.run_left(1_000, 100));
    assert_eq!(out[2_999], 0.25);
    rig.send(Message::Bypass(1, 1, false));
    out.extend(rig.run_left(1_000, 100));
    assert_eq!(out[3_999], 0.75);
    assert!(steepest(&out[1..]) < 0.01, "{}", steepest(&out[1..]));
}

thread_local! {
    pub(super) static CLOCK: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// An instrument in another process: it does its work while the engine looks
/// elsewhere, and is done a while after `begin`.
struct Remote {
    takes: Duration,
    started: Option<(Instant, Instant)>,
    level: f32,
}

impl Remote {
    fn new(takes: Duration) -> Self {
        Self {
            takes,
            started: None,
            level: 0.25,
        }
    }
}

impl AudioProcessor for Remote {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        unreachable!("the engine uses begin and finish");
    }

    fn begin(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        end: Instant,
        l: &[f32],
        _: &[f32],
    ) -> bool {
        assert!(self.started.is_none());
        self.level += l[0];
        self.started = Some((now(), end));
        true
    }

    fn finish(&mut self, until: Instant, left: &mut [f32], right: &mut [f32]) -> bool {
        let (started, deadline) = self.started.expect("begin came first");
        let ready = started + self.takes;
        // All the processors work during the same wait.
        let now = now().max(ready.min(until));
        CLOCK.set(Some(now));
        if now < ready && now < deadline {
            return false;
        }
        let level = if now < ready { 0.0 } else { self.level };
        (self.level, self.started) = (0.25, None);
        left.fill(level);
        right.fill(level);
        true
    }
}

fn remote(millis: u64) -> Option<Box<dyn AudioProcessor>> {
    Some(Box::new(Remote::new(Duration::from_millis(millis))))
}

#[test]
fn processors_elsewhere_work_at_the_same_time() {
    CLOCK.set(Some(Instant::now()));
    let tracks = (1..=8).map(|key| PlanTrack {
        key,
        is_instrument: true,
        gain: 0.125,
        ..PlanTrack::default()
    });
    let mut rig = Rig::new(plan(125.0, tracks.collect()));
    for key in 1..=8 {
        rig.send(Message::Insert(key, 0, remote(20)));
        rig.send(Message::Insert(key, 1, remote(20)));
    }
    // The effects fade in.
    rig.run(480, 480);
    let started = now();
    let out = rig.run_left(64, 64);
    // One after the other they would take 320 ms.
    assert!(
        now() - started < Duration::from_millis(160),
        "{:?}",
        now() - started
    );
    assert!((out[63] - 0.5).abs() < 1e-6, "{}", out[63]);
}

#[test]
fn a_late_processor_silences_only_its_own_track() {
    CLOCK.set(Some(Instant::now()));
    let tracks = (1..=3).map(|key| PlanTrack {
        key,
        is_instrument: true,
        ..PlanTrack::default()
    });
    let mut rig = Rig::new(plan(125.0, tracks.collect()));
    // The first one never finishes. The effects of the others have to wait for
    // their instruments, but not for that one.
    for key in 1..=3 {
        rig.send(Message::Insert(
            key,
            0,
            remote(if key == 1 { 60_000 } else { 1 }),
        ));
        rig.send(Message::Insert(
            key,
            1,
            effect(|l, _| l.iter_mut().for_each(|s| *s *= 0.5)),
        ));
        rig.send(Message::Insert(key, 2, remote(1)));
    }
    for _ in 0..10 {
        let mut out = [0.0; 96];
        let timing = Timing {
            now: 0,
            heard_at: 0,
            deadline: now() + Duration::from_millis(50),
        };
        rig.renderer.render(&mut out, 2, timing, &rig.playhead);
        assert!(now().saturating_duration_since(timing.deadline) < Duration::from_millis(50));
        let levels: Vec<_> = (rig.renderer.tracks.iter())
            .map(|track| (track.key, track.last_sample()))
            .collect();
        let sounds = |key| levels.iter().any(|(k, level)| *k == key && *level > 0.2);
        assert!(sounds(2) && sounds(3), "{levels:?}");
    }
}

#[test]
fn a_dead_processor_does_not_silence_the_others_in_long_callbacks() {
    CLOCK.set(Some(Instant::now()));
    let tracks = (1..=2).map(|key| PlanTrack {
        key,
        is_instrument: true,
        ..PlanTrack::default()
    });
    let mut rig = Rig::new(plan(125.0, tracks.collect()));
    rig.send(Message::Insert(1, 0, remote(60_000)));
    rig.send(Message::Insert(2, 0, remote(1)));
    let mut out = [0.0; 4 * MAX_BLOCK];
    for _ in 0..3 {
        let timing = Timing {
            now: 0,
            heard_at: 0,
            deadline: now() + Duration::from_millis(80),
        };
        rig.renderer.render(&mut out, 1, timing, &rig.playhead);
        let blocks: Vec<_> = out.chunks(MAX_BLOCK).map(|block| block[9]).collect();
        assert_eq!(blocks, [0.25; 4]);
        // Nor do they get their time by taking more of it.
        assert!(now().saturating_duration_since(timing.deadline) < Duration::from_millis(40));
    }
}

#[test]
fn a_gap_in_the_output_keeps_the_position_but_not_the_time() {
    let mut rig = Rig::new(notes_plan(&[]));
    rig.send(Message::Play);
    rig.run(4_800, 480);
    let run = rig.renderer.run.number;
    let position = rig.renderer.position();
    // A hundred milliseconds in which the device was away.
    rig.frames += 4_800;
    rig.run(480, 480);
    assert_eq!(rig.renderer.run.number, run + 1);
    let heard = rig.playhead.at(200_000_010).unwrap();
    assert!((heard.tick - position).abs() < 0.01 * BEAT as f64 / 960.0);
    rig.run(4_800, 480);
    assert_eq!(rig.renderer.run.number, run + 1);
}

#[test]
fn replaced_objects_come_back_instead_of_being_dropped() {
    let mut rig = Rig::with_garbage(notes_plan(&[]), RATE, 1);
    let recorder = rig.recorder();
    rig.insert(0, Some(recorder));
    rig.run(64, 64);
    // Two objects to retire, but the garbage ring holds one.
    rig.insert(0, None);
    rig.send(Message::Plan(Compiled::new(notes_plan(&[]), RATE)));
    rig.run(64, 64);
    assert_eq!(*rig.drops.lock().unwrap(), 0);
    assert!(matches!(rig.garbage.pop(), Ok(Garbage::Processor(_))));
    assert_eq!(*rig.drops.lock().unwrap(), 1);
    rig.run(64, 64);
    assert!(matches!(rig.garbage.pop(), Ok(Garbage::Plan(_))));
    // So does one for a slot or a track that does not exist.
    let recorder = rig.recorder();
    rig.insert(99, Some(recorder));
    rig.run(64, 64);
    assert!(matches!(rig.garbage.pop(), Ok(Garbage::Processor(_))));
    let recorder = rig.recorder();
    rig.send(Message::Insert(77, 0, Some(recorder)));
    rig.run(64, 64);
    assert!(matches!(rig.garbage.pop(), Ok(Garbage::Processor(_))));
}

// ---- playing live ------------------------------------------------------------

const HIT: NoteKind = NoteKind::On { velocity: 0.5 };
const PEDAL: NoteKind = NoteKind::Control {
    controller: 64,
    value: 1.0,
};
const PEDAL_UP: NoteKind = NoteKind::Control {
    controller: 64,
    value: 0.0,
};

/// Unlike Recorder, this can be run under the allocator guard.
struct Capture(Producer<Played>);
type Played = (i64, u8, NoteKind);

impl AudioProcessor for Capture {
    fn process(
        &mut self,
        clock: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        for e in notes {
            self.0
                .push((
                    clock.continuous_samples + i64::from(e.offset),
                    e.key,
                    e.kind,
                ))
                .unwrap();
        }
    }
}

fn layers(keys: &[TrackKey]) -> (Rig, Vec<Consumer<Played>>) {
    let tracks = keys
        .iter()
        .map(|&key| PlanTrack {
            key,
            ..instrument(&[])
        })
        .collect();
    let mut rig = Rig::new(plan(125., tracks));
    let logs = keys
        .iter()
        .map(|&key| {
            let (send, read) = RingBuffer::new(256);
            rig.send(Message::Insert(key, 0, Some(Box::new(Capture(send)))));
            read
        })
        .collect();
    rig.listen(keys);
    (rig, logs)
}

#[test]
fn every_layer_gets_the_full_block_at_the_same_sample_without_allocating() {
    let before = crate::engine::realtime::violations_on_this_thread();
    for count in [2, 40] {
        let keys: Vec<_> = (1..=count).collect();
        for frames in [1, 7, 32, 127, 256, 511, 512, 1024] {
            let (mut rig, logs) = layers(&keys);
            let mut out = vec![0.; frames * 2];
            let limit = crate::renderer::midi_performance::MAX_LIVE as u8;
            for key in 0..limit {
                rig.play_live(HIT, key);
            }
            for key in 0..limit {
                rig.play_live(NoteKind::Off, key);
            }
            for _ in 0..(4 + 48 / frames) {
                let _guard = crate::AudioThreadGuard::enter();
                rig.render(&mut out, 2);
            }
            let at = (frames + 48) as i64;
            for mut log in logs {
                for key in 0..limit {
                    assert_eq!(log.pop().unwrap(), (at, key, HIT));
                }
                let off = log.pop().unwrap();
                assert!(off.0 > at && off.1 == 0 && off.2 == NoteKind::Off);
                for key in 1..limit {
                    assert_eq!(log.pop().unwrap(), (off.0, key, NoteKind::Off));
                }
                assert!(log.pop().is_err());
            }
        }
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
}

#[test]
fn a_release_lost_to_a_full_queue_cannot_leave_a_layer_sounding() {
    let (mut rig, mut logs) = layers(&[1, 2]);
    rig.play_live(HIT, 60);
    rig.play_live(PEDAL, 0);
    rig.run(256, 64);
    while rig.live.push(0, HIT, 62) {}
    assert!(!rig.live.push(0, NoteKind::Off, 60));
    rig.run(2048, 64);
    for log in &mut logs {
        let heard: Vec<_> = std::iter::from_fn(|| log.pop().ok())
            .map(|(_, k, kind)| (k, kind))
            .collect();
        assert_eq!(
            heard,
            [(60, HIT), (0, PEDAL), (60, NoteKind::Off), (0, PEDAL_UP)]
        );
    }
}

#[test]
fn changing_layers_keeps_pending_strikes_and_releases_with_their_instruments() {
    let (mut rig, mut logs) = layers(&[1, 2, 3]);
    rig.listen(&[1, 2]);
    rig.play_live(HIT, 60);
    rig.play_live(PEDAL, 0);
    // The first two messages are still waiting for their sample.
    rig.listen(&[2, 3]);
    rig.play_live(HIT, 61);
    rig.run(600, 64);
    rig.set_plan(rig.renderer.plan.plan.clone());
    rig.listen(&[3]);
    rig.play_live(NoteKind::Off, 60);
    rig.play_live(NoteKind::Off, 61);
    rig.play_live(PEDAL_UP, 0);
    rig.run(600, 64);
    let read = |log: &mut Consumer<_>| std::iter::from_fn(|| log.pop().ok()).collect::<Vec<_>>();
    let a = read(&mut logs[0]);
    let b = read(&mut logs[1]);
    let c = read(&mut logs[2]);
    assert_eq!(
        a,
        [
            (112, 60, HIT),
            (112, 0, PEDAL),
            (712, 60, NoteKind::Off),
            (712, 0, PEDAL_UP)
        ]
    );
    assert_eq!(c, [(112, 61, HIT), (712, 61, NoteKind::Off)]);
    assert_eq!(b, [a[0], a[1], c[0], a[2], c[1], a[3]]);
}

#[test]
fn replacing_one_instrument_and_stopping_do_not_replay_pending_keys() {
    let (mut rig, mut logs) = layers(&[1, 2]);
    rig.play_live(HIT, 60);
    rig.play_live(PEDAL, 0);
    rig.run(256, 64);
    rig.play_live(HIT, 61);
    rig.send(Message::Instrument(
        1,
        rig.live.next(),
        Some(rig.recorder()),
    ));
    rig.run(256, 64);
    rig.play_live(HIT, 62);
    rig.send(Message::Stop(rig.live.next()));
    rig.run(256, 64);
    assert!(rig.take_events().is_empty());
    let second: Vec<_> = std::iter::from_fn(|| logs[1].pop().ok())
        .map(|(_, k, kind)| (k, kind))
        .collect();
    assert_eq!(
        second,
        [
            (60, HIT),
            (0, PEDAL),
            (61, HIT),
            (60, NoteKind::Off),
            (61, NoteKind::Off),
            (0, PEDAL_UP)
        ]
    );
}

#[test]
fn live_notes_sound_while_stopped_after_a_steady_delay() {
    let mut rig = Rig::with_notes(&[]);
    rig.listen(&[TRACK]);
    let mut played = Vec::new();
    for n in 0..20u64 {
        // At any moment, between two callbacks of 10 ms.
        rig.run(480, 480);
        let now = rig.frames * 1_000_000_000 / 48_000;
        let ago = (n * 37) % 480;
        rig.live.push(now - ago * 1_000_000_000 / 48_000, HIT, 60);
        played.push((rig.frames - ago) as i64);
    }
    rig.run(2_000, 480);
    let heard: Vec<_> = (rig.take_log().iter())
        .filter(|e| e.2)
        .map(|e| e.0)
        .collect();
    let delays: Vec<_> = heard.iter().zip(&played).map(|(h, p)| h - p).collect();
    // One callback, and the margin of a millisecond.
    assert_eq!(delays, [480 + 48; 20]);
}

#[test]
fn live_events_of_the_same_moment_keep_their_order() {
    let mut rig = Rig::with_notes(&[]);
    rig.listen(&[TRACK]);
    rig.run(512, 256);
    // A drum pad presses and releases at once, and the pedal goes down just in time
    // to hold the second key.
    let played = [
        (60, HIT),
        (60, NoteKind::Off),
        (61, HIT),
        (0, PEDAL),
        (61, NoteKind::Off),
    ];
    for (key, kind) in played {
        rig.play_live(kind, key);
    }
    rig.run(2_000, 256);
    let heard: Vec<_> = (rig.take_events().iter()).map(|e| (e.1, e.2)).collect();
    assert_eq!(heard, played);
}

const MS: u64 = 1_000_000;

/// A callback at `now`, which is heard `late` later. Both in milliseconds.
fn render_at(rig: &mut Rig, now: u64, late: u64, frames: usize) {
    let timing = Timing {
        now: now * MS,
        heard_at: (now + late) * MS,
        deadline: super::now() + Duration::from_secs(30),
    };
    let mut out = vec![0.0; frames * 2];
    rig.renderer.render(&mut out, 2, timing, &rig.playhead);
}

#[test]
fn keys_that_were_pressed_while_there_was_no_audio_stay_silent() {
    let mut rig = Rig::with_notes(&[]);
    rig.listen(&[TRACK]);
    rig.live.push(0, HIT, 50);
    for now in [0, 10, 20] {
        render_at(&mut rig, now, 0, 480);
    }
    assert_eq!(rig.take_log().len(), 1);
    for n in 0..40 {
        rig.live.push((100 + 10 * n) * MS, HIT, 60 + n as u8);
        rig.live
            .push((105 + 10 * n) * MS, NoteKind::Off, 60 + n as u8);
    }
    // The one that sounded before has to end all the same.
    rig.live.push(600 * MS, NoteKind::Off, 50);
    // This was just now.
    rig.live.push(8_990 * MS, HIT, 51);
    for now in [9_000, 9_010, 9_020] {
        render_at(&mut rig, now, 0, 480);
    }
    let log: Vec<_> = (rig.take_log().iter()).map(|e| (e.1, e.2)).collect();
    assert_eq!(log, [(50, OFF), (51, ON)]);
}

#[test]
fn another_output_with_less_latency_shortens_the_live_delay_at_once() {
    let mut rig = Rig::with_notes(&[]);
    for n in 0..20 {
        render_at(&mut rig, n * 20, 30, 960);
    }
    assert_eq!(rig.renderer.live_delay_nanos(), 51 * MS);
    for n in 0..3 {
        render_at(&mut rig, 600 + n * 2, 5, 96);
    }
    assert_eq!(rig.renderer.live_delay_nanos(), 8 * MS);
}

#[test]
fn stop_releases_live_keys_also_when_nothing_is_playing() {
    let mut rig = Rig::with_notes(&[]);
    rig.listen(&[TRACK]);
    rig.run(512, 256);
    rig.play_live(HIT, 60);
    rig.play_live(PEDAL, 0);
    rig.run(1_024, 256);
    rig.take_events();
    rig.send(Message::Stop(0));
    rig.run(256, 256);
    let heard: Vec<_> = (rig.take_events().iter()).map(|e| (e.1, e.2)).collect();
    assert_eq!(heard, [(60, NoteKind::Off), (0, PEDAL_UP)]);
}

#[test]
fn a_live_key_and_a_key_of_the_plan_share_a_note() {
    // Both hold key 60, and the live player holds it longer.
    let mut rig = Rig::with_notes(&[(10 * T, 100 * T, 60)]);
    rig.listen(&[TRACK]);
    rig.send(Message::Play);
    rig.play_live(HIT, 60);
    rig.run(2_400 + 1_200, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(1_000, 100);
    let log = rig.take_log();
    let ons = log.iter().filter(|e| e.2).count();
    assert_eq!((log.len(), ons), (4, 2), "{log:?}");
    assert!(!log[3].2 && log[3].0 > 3_600, "{log:?}");
    // Nothing happens for a key that was not down.
    rig.play_live(NoteKind::Off, 61);
    rig.run(1_000, 100);
    assert_eq!(rig.take_log(), []);
}

#[test]
fn live_keys_outlast_the_cycle_and_selection_but_not_a_stop() {
    let other = PlanTrack {
        key: 2,
        ..instrument(&[])
    };
    let mut rig = Rig::new(plan(125.0, vec![instrument(&[(0, BEAT, 50)]), other]));
    rig.insert(0, Some(rig.recorder()));
    rig.listen(&[TRACK]);
    rig.send(Message::Loop(Some((0, BEAT / 2))));
    rig.send(Message::Play);
    rig.run(100, 100);
    rig.play_live(HIT, 60);
    rig.play_live(PEDAL, 0);
    rig.run(FRAMES_PER_BEAT, 100);
    let of_live = |rig: &Rig| -> Vec<_> {
        let events = rig.take_events();
        let live = events.into_iter().filter(|e| e.1 != 50);
        live.map(|(_, key, kind)| (key, kind)).collect()
    };
    // Two laps have passed, and the pedal and the key are still down.
    assert_eq!(of_live(&rig), [(60, HIT), (0, PEDAL)]);

    rig.send(Message::Stop(0));
    rig.run(100, 100);
    assert_eq!(of_live(&rig), [(60, NoteKind::Off), (0, PEDAL_UP)]);

    rig.play_live(HIT, 61);
    rig.run(1_000, 100);
    rig.listen(&[2]);
    rig.run(100, 100);
    assert_eq!(of_live(&rig), [(61, HIT)]);
    rig.play_live(HIT, 62);
    rig.play_live(NoteKind::Off, 61);
    rig.run(1_000, 100);
    assert_eq!(of_live(&rig), [(61, NoteKind::Off)]);
}

#[test]
fn a_jump_leaves_a_controller_to_the_player_who_holds_it() {
    let mut track = instrument(&[]);
    let wheel = |value| NoteKind::Control {
        controller: 1,
        value,
    };
    track.controls = [PlanControl {
        tick: 0,
        kind: wheel(0.5),
    }]
    .into();
    let mut rig = Rig::new(plan(125.0, vec![track]));
    rig.insert(0, Some(rig.recorder()));
    rig.listen(&[TRACK]);
    rig.send(Message::Play);
    rig.run(200, 100);
    rig.play_live(wheel(1.0), 0);
    rig.run(1_000, 100);
    rig.send(Message::Seek(BEAT));
    rig.run(1_000, 100);
    let kinds: Vec<_> = rig.take_events().iter().map(|e| e.2).collect();
    assert_eq!(kinds, [wheel(0.5), wheel(1.0)]);
    // After a stop, the song has it again.
    rig.send(Message::Stop(0));
    rig.send(Message::Play);
    rig.run(200, 100);
    let kinds: Vec<_> = rig.take_events().iter().map(|e| e.2).collect();
    assert_eq!(kinds, [wheel(0.5)]);
}

#[test]
fn processors_are_reset_when_playback_stops_jumps_or_loops() {
    struct Resets(Arc<Mutex<usize>>);
    impl AudioProcessor for Resets {
        fn reset(&mut self) {
            *self.0.lock().unwrap() += 1;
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
    let resets = Arc::new(Mutex::new(0));
    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(0, Some(Box::new(Resets(resets.clone()))));
    rig.insert(5, Some(Box::new(Resets(resets.clone()))));
    rig.run(100, 100);
    let count = |rig: &mut Rig, message: Message, frames| {
        rig.send(message);
        rig.run(frames, 100);
        std::mem::take(&mut *resets.lock().unwrap())
    };
    assert_eq!(count(&mut rig, Message::Play, 100), 0);
    assert_eq!(count(&mut rig, Message::Seek(BEAT), 100), 2);
    let lap = Some((BEAT, 2 * BEAT));
    assert_eq!(count(&mut rig, Message::Loop(lap), FRAMES_PER_BEAT), 2);
    assert_eq!(count(&mut rig, Message::Stop(0), 100), 2);
    assert_eq!(count(&mut rig, Message::Stop(0), 100), 0);
    // It will not be told what happens from now on.
    assert_eq!(count(&mut rig, Message::Bypass(TRACK, 0, true), 1_000), 1);
}

// ---- metronome and recording ---------------------------------------------------

/// The frames on which the metronome clicks, if nothing else sounds.
fn clicks(audio: &[f32]) -> Vec<usize> {
    let is_silent = |frame: &[f32]| frame == [0.0, 0.0];
    let mut clicks = Vec::new();
    let mut silent_for = usize::MAX;
    for (i, frame) in audio.as_chunks::<2>().0.iter().enumerate() {
        if is_silent(frame) {
            silent_for = silent_for.saturating_add(1);
        } else {
            // The wave of a click crosses zero, but never stays there.
            if silent_for > 10 {
                clicks.push(i);
            }
            silent_for = 0;
        }
    }
    clicks
}

fn signature(beats: u8, unit: u8) -> Option<TimeSignature> {
    TimeSignature::new(beats, unit)
}

/// A rig that plays with the metronome, with one signature.
fn metronome_rig(rate: f64, bpm: f64, (beats, unit): (u8, u8)) -> Rig {
    let mut song = plan(bpm, vec![instrument(&[])]);
    song.bars.set(0, signature(beats, unit));
    let mut rig = Rig::with_rate(song, rate);
    rig.send(Message::Metronome(true));
    rig.send(Message::Play);
    rig
}

#[test]
fn the_metronome_stays_exact_in_a_ten_minute_cycle_in_seven_eight() {
    // Beats and laps that are not a whole number of frames, so that any
    // rounding would add up.
    let bar = 7 * BEAT / 2;
    for (rate, bpm, callback) in [
        (44_100.0, 133.0, 256),
        (48_000.0, 97.3, 333),
        (48_000.0, 120.0, 512),
    ] {
        let mut rig = metronome_rig(rate, bpm, (7, 8));
        // Bars 2 and 3.
        rig.send(Message::Loop(Some((bar, 3 * bar))));
        rig.send(Message::Seek(bar));
        let frames = (600.0 * rate) as usize;
        let heard = clicks(&rig.run(frames, callback));
        // An eighth is half a quarter note. A click belongs to the frame during
        // which it is due.
        let per_beat = rate * 60.0 / bpm / 2.0;
        let due: Vec<_> = (0..)
            .map(|n| (f64::from(n) * per_beat + FRAME_EPSILON) as usize)
            .take_while(|frame| *frame < frames)
            .collect();
        assert!(due.len() > 1_900, "{} clicks", due.len());
        assert_eq!(heard.len(), due.len());
        let wrong = heard.iter().zip(&due).find(|(heard, due)| heard != due);
        assert_eq!(wrong, None, "{bpm} bpm at {rate} Hz");
    }
}

/// Counts how often the wave of the click at `frame` crosses zero. The one at the
/// start of a bar has a higher pitch.
fn crossings(audio: &[f32], frame: usize) -> usize {
    let click: Vec<_> = audio[frame * 2..][..1_000].iter().step_by(2).collect();
    (click.windows(2))
        .filter(|w| (*w[0] > 0.0) != (*w[1] > 0.0))
        .count()
}

#[test]
fn the_metronome_marks_bars_and_follows_a_new_signature() {
    let mut rig = metronome_rig(RATE, 125.0, (3, 4));
    let mut song = notes_plan(&[]);
    song.bars.set(0, signature(3, 4));
    song.bars.set(3 * BEAT, signature(2, 8));
    rig.set_plan(song);
    let audio = rig.run(5 * FRAMES_PER_BEAT, 512);
    let half = FRAMES_PER_BEAT / 2;
    assert_eq!(clicks(&audio), [0, 2, 4, 6, 7, 8, 9].map(|n| n * half));
    let bar = crossings(&audio, 0);
    assert_eq!([6, 8].map(|n| crossings(&audio, n * half)), [bar, bar]);
    assert!(
        [2, 4, 7, 9]
            .iter()
            .all(|n| crossings(&audio, n * half) < bar)
    );
}

/// The frame and the level of every click, and whether it has the pitch of a bar.
fn accents(audio: &[f32]) -> Vec<(usize, f32, bool)> {
    let of_bar = crossings(audio, clicks(audio)[0]);
    (clicks(audio).into_iter())
        .map(|frame| {
            let is_bar = crossings(audio, frame) == of_bar;
            // A click begins at its full level.
            (frame, audio[frame * 2], is_bar)
        })
        .collect()
}

#[test]
fn the_metronome_accents_the_groups_of_six_eight_and_twelve_eight() {
    let half = FRAMES_PER_BEAT / 2;
    let (strong, medium, weak) = ((0.25, true), (0.25, false), (0.125, false));
    for beats in [6, 9, 12] {
        let mut rig = metronome_rig(RATE, 125.0, (beats, 8));
        let heard = accents(&rig.run(2 * usize::from(beats) * half, 333));
        let due = (0..2 * usize::from(beats)).map(|n| {
            let (level, is_bar) = match n % usize::from(beats) {
                0 => strong,
                3 | 6 | 9 => medium,
                _ => weak,
            };
            (n * half, level, is_bar)
        });
        assert_eq!(heard, due.collect::<Vec<_>>(), "{beats}/8");
    }
    // All others have two kinds of clicks, and the same level for both.
    for (beats, unit) in [(4, 4), (3, 4), (3, 8), (5, 8), (7, 8)] {
        let per_beat = FRAMES_PER_BEAT * 4 / usize::from(unit);
        let mut rig = metronome_rig(RATE, 125.0, (beats, unit));
        let heard = accents(&rig.run(2 * usize::from(beats) * per_beat, 333));
        let due = (0..2 * usize::from(beats))
            .map(|n| (n * per_beat, 0.25, n.is_multiple_of(beats.into())));
        assert_eq!(heard, due.collect::<Vec<_>>(), "{beats}/{unit}");
    }
}

#[test]
fn a_cycle_and_a_count_in_from_the_middle_of_a_bar_keep_the_accents_of_six_eight() {
    let eighth = BEAT / 2;
    let levels = |audio: &[f32]| -> Vec<f32> {
        let heard = clicks(audio);
        let due: Vec<_> = (0..heard.len()).map(|n| n * FRAMES_PER_BEAT / 2).collect();
        assert_eq!(heard, due);
        heard.iter().map(|frame| audio[frame * 2]).collect()
    };
    // From the third eighth of a bar to the third one of the next.
    let mut rig = metronome_rig(RATE, 125.0, (6, 8));
    rig.send(Message::Loop(Some((2 * eighth, 8 * eighth))));
    rig.send(Message::Seek(2 * eighth));
    let lap = [0.125, 0.25, 0.125, 0.125, 0.25, 0.125];
    let audio = rig.run(6 * FRAMES_PER_BEAT, 512);
    assert_eq!(levels(&audio), [lap, lap].concat());

    // One bar before the fifth eighth of the second bar, and on into the song.
    let mut song = notes_plan(&[]);
    song.bars.set(0, signature(6, 8));
    let mut rig = Rig::new(song);
    rig.send(Message::Metronome(true));
    rig.send(Message::Record(10 * eighth, 1));
    let audio = rig.run(4 * FRAMES_PER_BEAT, 512);
    assert_eq!(
        levels(&audio),
        [0.125, 0.125, 0.25, 0.125, 0.125, 0.25, 0.125, 0.125]
    );

    // After a bar of 4/4, it counts in as the 6/8 that is recorded.
    let mut song = notes_plan(&[]);
    song.bars.set(4 * BEAT, signature(6, 8));
    let mut rig = Rig::new(song);
    rig.send(Message::Record(4 * BEAT, 1));
    let audio = rig.run(3 * FRAMES_PER_BEAT, 512);
    assert_eq!(levels(&audio), [0.25, 0.125, 0.125, 0.25, 0.125, 0.125]);
    let is_bar: Vec<_> = accents(&audio).iter().map(|click| click.2).collect();
    assert_eq!(is_bar, [true, false, false, false, false, false]);
}

#[test]
fn the_metronome_is_silent_when_off_or_stopped() {
    let mut rig = metronome_rig(RATE, 125.0, (4, 4));
    assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)).len(), 2);
    rig.send(Message::Metronome(false));
    assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)), []);
    rig.send(Message::Metronome(true));
    rig.send(Message::Stop(0));
    assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)), []);
}

#[test]
fn a_count_in_clicks_before_the_song_and_then_the_song_plays() {
    // Two bars of 3/4 before bar 1, and before a place in the middle of bar 3.
    for (from, first_click) in [(0, 0), (6 * BEAT + BEAT / 2, FRAMES_PER_BEAT / 2)] {
        let note = (from, from + BEAT, 60);
        let mut song = notes_plan(&[(0, 99 * BEAT, 40), note]);
        song.bars.set(0, signature(3, 4));
        let mut rig = Rig::new(song);
        rig.insert(0, Some(rig.recorder()));
        rig.send(Message::Record(from, 2));
        rig.run(1, 1);
        let heard = rig.playhead.at(0).unwrap();
        assert_eq!(
            (heard.tick, heard.pass, heard.playing),
            ((from - 6 * BEAT) as f64, 0, true)
        );

        let audio = rig.run(8 * FRAMES_PER_BEAT - 1, 333);
        let due: Vec<_> = (0..6).map(|n| n * FRAMES_PER_BEAT + first_click).collect();
        let heard: Vec<_> = clicks(&audio).iter().map(|click| click + 1).collect();
        // The very first one was in the frame before.
        assert_eq!(heard[1..], due[1..]);
        // The note at the start is played, at the exact frame. Nothing before it.
        let log = rig.take_log();
        let start = 6 * FRAMES_PER_BEAT as i64;
        assert!(log.iter().all(|e| e.0 >= start), "{log:?}");
        assert!(log.contains(&(start, 60, ON)), "{log:?}");
        assert_eq!(rig.renderer.state, State::Playing);
    }
}

#[test]
fn stopping_the_count_in_waits_at_the_place_to_record() {
    let mut rig = Rig::with_notes(&[(2 * BEAT, 3 * BEAT, 60)]);
    rig.send(Message::Record(2 * BEAT, 1));
    rig.run(1_000, 100);
    rig.send(Message::Stop(0));
    rig.run(100, 100);
    assert_eq!(rig.renderer.position(), (2 * BEAT) as f64);
    assert_eq!(rig.take_log(), []);
    rig.send(Message::Play);
    rig.run(100, 100);
    assert_eq!(rig.take_log().len(), 1);
}

// ---- what plugins are told -------------------------------------------------------

struct TransportRecorder(Arc<Mutex<Vec<Transport>>>);
impl AudioProcessor for TransportRecorder {
    fn process(
        &mut self,
        transport: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        self.0.lock().unwrap().push(*transport);
    }
}

#[test]
fn the_transport_tells_the_bar_and_never_goes_below_zero() {
    let bar = 7 * BEAT / 2;
    // The cycle starts with the project, or where 4/4 ends.
    for start in [0, 4 * BEAT] {
        let seen = Arc::default();
        let mut rig = metronome_rig(RATE, 133.0, (4, 4));
        let mut song = plan(133.0, vec![instrument(&[])]);
        song.bars.set(start, signature(7, 8));
        rig.set_plan(song);
        rig.send(Message::Loop(Some((start, start + 2 * bar))));
        rig.send(Message::Record(start, 1));
        rig.insert(1, Some(Box::new(TransportRecorder(Arc::clone(&seen)))));
        rig.run(20 * FRAMES_PER_BEAT, 256);
        let seen = seen.lock().unwrap();
        assert!(
            seen.windows(2)
                .all(|blocks| blocks[0].continuous_samples < blocks[1].continuous_samples)
        );
        let start = start as f64 / BEAT as f64;
        for t in &*seen {
            assert!(t.position_beats >= start && t.position_samples >= 0);
            assert_eq!(t.time_signature, (7, 8), "{t:?}");
            assert_eq!(t.loop_beats, Some((start, start + 7.0)));
            let in_bar = t.position_beats - t.bar_start_beats;
            assert!((0.0..3.5).contains(&in_bar), "{t:?}");
            // One bar of 4/4 comes before it, or nothing.
            let number = (t.bar_start_beats - start) / 3.5 + f64::from(start > 0.0);
            assert_eq!(f64::from(t.bar), number, "{t:?}");
        }
        assert!(seen.iter().any(|t| t.bar_start_beats == start + 3.5));
        // Not playing while counting in.
        assert!(!seen[0].playing && seen.last().unwrap().playing);
    }
}

/// So something that keeps time with the bars sounds the same with blocks of every size.
#[test]
fn a_time_signature_is_told_in_its_frame() {
    for size in [1, 100, 512] {
        let seen = Arc::default();
        let mut song = plan(133.0, vec![instrument(&[])]);
        song.bars.set(4 * BEAT, signature(3, 4));
        song.bars.set(7 * BEAT, signature(7, 8));
        let mut rig = Rig::new(song);
        rig.insert(1, Some(Box::new(TransportRecorder(Arc::clone(&seen)))));
        rig.send(Message::Play);
        rig.run(200_000, size);
        let seen = seen.lock().unwrap();
        // The frame during which it is due.
        for (beats, told) in [(4.0, (3, 4)), (7.0, (7, 8))] {
            let first = seen.iter().find(|t| t.time_signature == told).unwrap();
            let due = beats * 60.0 / 133.0 * RATE;
            assert_eq!(first.continuous_samples, due as i64, "{size}");
        }
    }
}

#[test]
fn a_plugin_sees_stop_on_the_first_block() {
    let mut rig = Rig::with_notes(&[]);
    let seen = Arc::default();
    rig.insert(1, Some(Box::new(TransportRecorder(Arc::clone(&seen)))));
    rig.send(Message::Play);
    rig.run(512, 512);
    rig.send(Message::Stop(0));
    rig.run(64, 64);
    let blocks = seen.lock().unwrap();
    assert!(blocks[0].playing && !blocks[1].playing);
    assert_eq!(blocks[1].continuous_samples, 512);
}

// ---- safety ------------------------------------------------------------------------

#[test]
fn effects_receive_no_notes_and_stereo_output_maps_to_device_channels() {
    let mut rig = Rig::with_notes(&[(0, 30 * T, 64)]);
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.25);
            r.fill(0.75);
        }),
    );
    let mut log = Rig::with_notes(&[]);
    std::mem::swap(&mut log.log, &mut rig.log);
    let recorder = rig.recorder();
    rig.insert(2, Some(recorder));
    rig.send(Message::Play);
    rig.run(480, 480);
    assert_eq!(rig.take_log(), []);
    let mut mono = [0.0; 4];
    rig.render(&mut mono, 1);
    assert_eq!(mono, [0.5; 4]);
    let mut surround = [1.0; 4];
    rig.render(&mut surround, 4);
    assert_eq!(surround, [0.25, 0.75, 0.0, 0.0]);
}

/// Produces NaN and runaway levels.
fn broken() -> Option<Box<dyn AudioProcessor>> {
    effect(|l, r| {
        l.fill(f32::NAN);
        r.fill(1e30);
        l[0] = f32::MAX;
        r[0] = f32::MAX;
    })
}

#[test]
fn a_broken_instrument_does_not_reach_the_effect() {
    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(0, broken());
    rig.insert(
        1,
        effect(|l, r| {
            let is_fine = l.iter().chain(r.iter()).all(|s| s.abs() <= 1_000_000.0);
            l.fill(if is_fine { 0.5 } else { -0.5 });
        }),
    );
    rig.run(512, 512);
    let out = rig.run_left(512, 128);
    assert!(out.iter().all(|s| *s == 0.5));
}

#[test]
fn output_is_finite_and_bounded_whatever_a_plugin_does() {
    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(1, broken());
    rig.insert(2, effect(|l, _| l.fill(900_000.0)));
    let out = rig.run(512, 128);
    assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    assert!(rig.renderer.take_peaks()[0] > 100.0);
}

#[test]
fn test_synth_is_audible_while_a_note_is_held() {
    let mut rig = Rig::new(notes_plan(&[(0, BEAT, 69)]));
    rig.insert(0, Some(Box::new(TestSynth::new(RATE))));
    rig.send(Message::Play);
    let out = rig.run(3 * FRAMES_PER_BEAT, 512);
    let peak =
        |range: std::ops::Range<usize>| out[range].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak(0..FRAMES_PER_BEAT) > 0.1);
    assert_eq!(peak(4 * FRAMES_PER_BEAT..out.len()), 0.0);
}

/// A song with `clips` audio tracks and `synths` instrument tracks, all sounding.
fn busy_song(clips: usize, synths: usize) -> Rig {
    let sine: Arc<[f32]> = (0..960_000)
        .map(|i| ((i / 2) as f32 * 0.05).sin() * 0.02)
        .collect();
    let mut tracks: Vec<_> = (0..clips)
        .map(|n| {
            let start = n as Ticks * T;
            audio(
                1_000 + n as TrackKey,
                vec![clip(start, start + 9 * BEAT, &sine)],
            )
        })
        .collect();
    tracks.extend((0..synths).map(|n| {
        let notes: Vec<_> = (0..400)
            .map(|i| {
                (
                    i * BEAT / 8,
                    (i + 2) * BEAT / 8,
                    40 + ((i * 7 + n as i64) % 40) as u8,
                )
            })
            .collect();
        PlanTrack {
            key: 1 + n as TrackKey,
            pan: 0.3,
            controls: (0..1_000)
                .map(|i| PlanControl {
                    tick: i * 10 * T,
                    kind: NoteKind::PitchBend(i as f32 / 1_000.0),
                })
                .collect(),
            ..instrument(&notes)
        }
    }));
    let mut rig = Rig::new(plan(125.0, tracks));
    for n in 0..synths {
        let synth = Box::new(TestSynth::new(RATE));
        rig.send(Message::Insert(1 + n as TrackKey, 0, Some(synth)));
        rig.send(Message::Insert(
            1 + n as TrackKey,
            1,
            Some(Box::new(Late::new(n * 10))),
        ));
    }
    rig
}

#[test]
fn the_audio_thread_never_allocates() {
    let mut rig = busy_song(16, 16);
    rig.listen(&[1]);
    rig.send(Message::Loop(Some((0, BEAT))));
    rig.send(Message::Metronome(true));
    let mut out = vec![0.0; 480 * 2];
    let mut plans: Vec<_> = (0..8)
        .map(|n| {
            let mut song = rig.renderer.plan.plan.clone();
            song.tracks[n].clips = [].into();
            song.tracks[20].notes = [].into();
            song.tracks[21].performance = [take(n as u128 + 1, 0, BEAT)].into();
            song.tracks[21].notes = notes(&[(0, BEAT, 90 + n as u8)]);
            song.tempo = Bpm::new(120.0 + n as f64 / 2.0).unwrap().into();
            Compiled::new(song, RATE)
        })
        .collect();
    let mut tracks: Vec<_> = (0..4)
        .map(|n| Track::new(500 + n, RATE, Arc::default()))
        .collect();
    let before = crate::engine::realtime::violations_on_this_thread();
    for n in 0..200 {
        match n % 20 {
            0 => rig.send(Message::Play),
            2 => rig.send(Message::Bypass(3, 1, n % 40 == 2)),
            4 => rig.listen(&[1 + n as TrackKey % 3]),
            6 => plans
                .pop()
                .into_iter()
                .for_each(|plan| rig.send(Message::Plan(plan))),
            8 => rig.send(Message::Seek(BEAT / 3)),
            10 => tracks
                .pop()
                .into_iter()
                .for_each(|t| rig.send(Message::AddTrack(t))),
            12 => rig.send(Message::RemoveTrack(500 + n as TrackKey / 40)),
            14 => rig.send(Message::Record(BEAT, 1)),
            16 => rig.send(Message::Stop(0)),
            _ => {}
        }
        rig.play_live(if n % 2 == 0 { HIT } else { NoteKind::Off }, 60);
        rig.play_live(PEDAL, 0);
        {
            let _guard = crate::engine::realtime::AudioThreadGuard::enter();
            rig.render(&mut out, 2);
        }
        drop(rig.garbage.pop());
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
}

#[test]
fn a_long_clip_goes_on_below_thousands_of_short_ones() {
    let ones: Arc<[f32]> = [0.5; 400_000].into();
    let click = impulse(10);
    let mut clips = vec![clip(0, 8 * BEAT, &ones)];
    clips.extend((1..5_000).map(|n| clip(n * BEAT, n * BEAT + T, &click)));
    let mut rig = Rig::new(plan(125.0, vec![audio(1, clips)]));
    rig.send(Message::Seek(6 * BEAT + BEAT / 2));
    rig.send(Message::Play);
    let out = rig.run_left(FRAMES_PER_BEAT, 480);
    assert!(out[300..].iter().all(|sample| *sample >= 0.5));
    assert_eq!(out[FRAMES_PER_BEAT / 2], 1.0);
}

/// How long a block of a busy song takes. Run it with
/// `cargo test --release -p moss-audio-engine -- --ignored --nocapture speed`.
#[test]
#[ignore = "a measurement"]
fn speed() {
    for (clips, synths) in [(0, 0), (32, 0), (0, 16), (32, 16), (100_000, 0)] {
        let mut rig = match clips {
            100_000 => {
                let click = impulse(10_000);
                let clips = |_| (0..12_500).map(|n| clip(n * BEAT, (n + 1) * BEAT, &click));
                let tracks = (1..9).map(|key| audio(key, clips(key).collect()));
                let mut rig = Rig::new(plan(125.0, tracks.collect()));
                rig.send(Message::Seek(12_000 * BEAT));
                rig
            }
            _ => busy_song(clips, synths),
        };
        rig.send(Message::Play);
        rig.run(4_800, 256);
        let mut out = vec![0.0; 256 * 2];
        let mut times = Vec::new();
        for _ in 0..800 {
            let started = Instant::now();
            rig.render(&mut out, 2);
            times.push(started.elapsed());
        }
        times.sort_unstable();
        println!(
            "{clips} clips, {synths} synths, 256 frames (5.3 ms): median {:.1?}, 99% {:.1?}",
            times[400], times[792]
        );
    }
}

#[test]
fn legacy_mix_hash() {
    let samples: Arc<[f32]> = (0..40000)
        .map(|i| ((i * 73 % 521) - 260) as f32 / 2048.0)
        .collect();
    let tracks = (1..=5)
        .map(|key| PlanTrack {
            gain: key as f32 * 0.15,
            pan: key as f32 * 0.3 - 0.9,
            ..audio(key, vec![clip(key as i64 * T, BEAT, &samples)])
        })
        .collect();
    let mut rig = Rig::new(plan(125.0, tracks));
    rig.insert(1, Some(Box::new(Late::new(303))));
    rig.send(Message::Play);
    let mut out = rig.run(5000, 231);
    let mut song = rig.renderer.plan.plan.clone();
    song.master_gain = 0.75;
    song.tracks[3].muted = true;
    rig.set_plan(song);
    out.extend(rig.run(5000, 177));
    let hash = out.iter().fold(0xcbf29ce484222325u64, |h, x| {
        (h ^ u64::from(x.to_bits())).wrapping_mul(0x100000001b3)
    });
    assert_eq!(hash, 3150345013050163619);
}

#[test]
#[ignore = "release timing"]
fn bus_cost() {
    let sound: Arc<[f32]> = (0..600_000)
        .map(|i| (i as f32 * 0.025).sin() * 0.005)
        .collect();
    for buses in [false, true] {
        let mut tracks: Vec<_> = (1..=100)
            .map(|key| PlanTrack {
                gain: 0.8,
                pan: 0.2,
                output: buses.then_some(101 + key % 8),
                ..audio(key, vec![clip(0, 20 * BEAT, &sound)])
            })
            .collect();
        if buses {
            tracks.extend((101..=109).map(|key| PlanTrack {
                output: (key != 109).then_some(109),
                ..audio(key, vec![])
            }));
        }
        let mut rig = Rig::new(plan(125.0, tracks));
        rig.send(Message::Play);
        rig.run(8192, 256);
        let mut out = [0.0; 512];
        let mut times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let start = Instant::now();
            rig.render(&mut out, 2);
            times.push(start.elapsed());
            std::hint::black_box(&out);
        }
        times.sort_unstable();
        println!(
            "100 tracks, buses={buses}, 256 frames, median {:?}, p99 {:?}",
            times[500], times[990]
        );
    }
}

mod helpers;
mod note_path;
mod punch;
mod routing;
mod track_renders;

#[test]
fn count_in_and_plugin_clock_use_the_tempo_at_the_punch() {
    let from = 4 * BEAT;
    let mut song = notes_plan(&[(from, from + BEAT, 60)]);
    song.tempo = moss_project_model::TempoMap::new(
        Bpm::new(60.).unwrap(),
        [
            (from, Bpm::default(), None),
            (from + BEAT, Bpm::new(80.).unwrap(), None),
        ],
    );
    let mut rig = Rig::new(song);
    let seen = Arc::default();
    rig.insert(0, Some(Box::new(TransportRecorder(Arc::clone(&seen)))));
    rig.send(Message::Record(from, 1));
    rig.run(120_100, 367);
    let log = seen.lock().unwrap();
    let first = log.iter().find(|t| t.playing).unwrap();
    assert_eq!(first.continuous_samples, 96_000);
    assert_eq!(first.position_samples, 192_000);
    assert_eq!(first.bpm, 120.);
    let change = log.iter().find(|t| t.bpm == 80.).unwrap();
    assert_eq!(change.continuous_samples, 120_000);
    assert_eq!(change.position_samples, 216_000);
}

#[test]
fn changing_tempo_keeps_the_note_and_retires_maps_off_the_audio_thread() {
    let mut rig = Rig::new(notes_plan(&[(0, 2 * BEAT, 60)]));
    let song = || {
        let mut plan = notes_plan(&[(0, 2 * BEAT, 60)]);
        plan.tempo = moss_project_model::TempoMap::new(
            Bpm::default(),
            [(BEAT, Bpm::new(60.).unwrap(), None)],
        );
        Compiled::new(plan, RATE)
    };
    let mut out = [0.; 960];
    let before = crate::engine::realtime::violations_on_this_thread();
    for _ in 0..3 {
        rig.send(Message::Plan(song()));
        {
            let _guard = crate::engine::realtime::AudioThreadGuard::enter();
            rig.render(&mut out, 2);
        }
        while rig.garbage.pop().is_ok() {}
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Play);
    rig.run(73000, 337);
    let events = rig.log.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[1].0 - events[0].0, 72000);
    assert_eq!(events[1].2, NoteKind::Off);
}

#[test]
#[ignore = "release timing, run alone"]
fn forty_tracks() {
    let samples: Arc<[f32]> = vec![0.01; 2 * 512 * 4096].into();
    let mut rig = Rig::new(plan(
        125.,
        (1..=40)
            .map(|id| audio(id, vec![clip(0, 120 * BEAT, &samples)]))
            .collect(),
    ));
    rig.send(Message::Play);
    let mut block = [0.; 1024];
    let mut times = vec![];
    for _ in 0..7 {
        let start = Instant::now();
        for _ in 0..512 {
            rig.render(&mut block, 2);
        }
        times.push(start.elapsed());
        assert_eq!(block, [0.3999999; 1024]);
    }
    times.sort();
    eprintln!("512 blocks, 40 tracks: {times:?}");
}

struct Key([[f32; MAX_BLOCK]; 2]);

impl AudioProcessor for Key {
    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        self.0[0][..l.len()].copy_from_slice(l);
        self.0[1][..r.len()].copy_from_slice(r);
    }
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        for i in 0..l.len() {
            l[i] += self.0[0][i];
            r[i] += self.0[1][i];
        }
        self.0.fill([0.; MAX_BLOCK]);
    }
}

#[test]
fn side_chain_aligns_at_the_slot_without_allocating() {
    for (before, source, after) in [
        (0, 0, 0),
        (700, 0, 7),
        (0, 791, 0),
        (81, 653, 211),
        (851, 32, 77),
    ] {
        for block in [1, 37, 512, 1103] {
            let mut main = audio(1, vec![clip(0, BEAT, &impulse(2000))]);
            main.side_chains[2] = Some(2);
            let mut key = audio(2, vec![clip(0, BEAT, &impulse(2000))]);
            key.output_is_off = true;
            key.gain = 0.;
            key.pan = 1.;
            let mut rig = Rig::new(plan(125., vec![main, key]));
            rig.insert(1, Some(Box::new(Late::new(before))));
            rig.insert(2, Some(Box::new(Key([[0.; MAX_BLOCK]; 2]))));
            rig.insert(3, Some(Box::new(Late::new(after))));
            rig.send(Message::Insert(2, 1, Some(Box::new(Late::new(source)))));
            rig.send(Message::Play);
            let mut samples = [0.; 4000];
            let count = crate::engine::realtime::violations_on_this_thread();
            {
                let _guard = crate::engine::realtime::AudioThreadGuard::enter();
                for chunk in samples.chunks_mut(2 * block) {
                    rig.render(chunk, 2);
                }
            }
            assert_eq!(count, crate::engine::realtime::violations_on_this_thread());
            let at = before.max(source) + after;
            assert_eq!(rig.renderer.latency(), at);
            assert_eq!(sounding(&samples), [2 * at, 2 * at + 1]);
            assert_eq!(&samples[2 * at..2 * at + 2], &[1., 1.]);
        }
    }
}

#[test]
fn side_chain_silent_tracks_mute_automation_and_switches() {
    let mut main = audio(1, vec![]);
    main.side_chains[1] = Some(2);
    let mut key = audio(2, vec![]);
    key.output_is_off = true;
    key.automation.mute =
        moss_project_model::Curve::new(moss_project_model::Motion::Step, [(0, 0.), (200, 1.)]);
    let mut other = key.clone();
    other.key = 3;
    other.automation.mute = None;
    let mut song = plan(125., vec![main, key, other]);
    let mut rig = Rig::new(song.clone());
    rig.insert(1, Some(Box::new(Key([[0.; MAX_BLOCK]; 2]))));
    for (id, sample) in [(2, 0.5), (3, -0.5)] {
        rig.send(Message::Insert(
            id,
            1,
            effect(move |l, r| {
                l.fill(sample);
                r.fill(sample);
            }),
        ));
    }
    rig.send(Message::Play);
    let first = rig.run_left(600, 43);
    assert_eq!(first[299], 0.5);
    assert_eq!(first[599], 0.);
    song.tracks[0].side_chains[1] = Some(3);
    rig.set_plan(song.clone());
    let next = rig.run_left(300, 27);
    assert!(next[0].abs() < 0.01 && steepest(&next) < 0.01 && next[299] == -0.5);
    song.tracks[2].muted = true;
    rig.set_plan(song);
    assert_eq!(rig.run_left(300, 87)[299], 0.);
}

#[test]
fn side_chain_circle_is_cut_in_key_order() {
    let mut a = audio(1, vec![]);
    let mut b = audio(2, vec![]);
    a.side_chains[1] = Some(2);
    b.side_chains[2] = Some(1);
    for tracks in [vec![a.clone(), b.clone()], vec![b, a]] {
        let p = Compiled::new(plan(125., tracks), RATE);
        let first = p.place_of(1).unwrap();
        let second = p.place_of(2).unwrap();
        assert_eq!(p.graph.nodes[first].detectors, [(second, 2)]);
        assert!(p.graph.nodes[second].detectors.is_empty());
    }
}

struct Kit {
    elapsed: usize,
    latency: usize,
    at: Option<usize>,
}

impl AudioProcessor for Kit {
    fn latency(&self) -> u32 {
        self.latency as u32
    }
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        self.at = self
            .latency
            .checked_sub(self.elapsed)
            .filter(|&i| i < l.len());
        self.elapsed += l.len();
        if let Some(i) = self.at {
            l[i] = 0.125;
            r[i] = 0.125;
        }
    }
    fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if let Some(i) = self.at {
            l[i] = 0.25 * f32::from(pair);
            r[i] = -l[i];
        }
    }
}

fn kit(latency: usize) -> Box<dyn AudioProcessor> {
    Box::new(Kit {
        latency,
        elapsed: 0,
        at: None,
    })
}

#[test]
fn output_pair_meets_a_send_before_the_bus_inserts() {
    for block in [1, 37, 512, 1024] {
        for (latency, other) in [(701, 3), (15, 681), (0, 0)] {
            let mut source = instrument(&[]);
            source.output_is_off = true;
            let mut send = audio(2, vec![clip(0, BEAT, &impulse(2000))]);
            send.output_is_off = true;
            send.sends = vec![crate::PlanSend {
                to: 3,
                gain: 1.,
                curve: None,
                tap: crate::Tap::PreFader,
                is_off: false,
            }]
            .into();
            let mut bus = audio(3, vec![]);
            bus.input = Some((1, 2));
            let mut rig = Rig::new(plan(125., vec![bus, send, source]));
            rig.insert(0, Some(kit(latency)));
            rig.insert(1, Some(Box::new(Late::new(21))));
            rig.send(Message::Insert(2, 1, Some(Box::new(Late::new(other)))));
            rig.send(Message::Insert(3, 1, Some(Box::new(Late::new(123)))));
            rig.send(Message::Play);
            let mut out = [0.; 4000];
            let count = crate::engine::realtime::violations_on_this_thread();
            {
                let _guard = crate::engine::realtime::AudioThreadGuard::enter();
                for chunk in out.chunks_mut(2 * block) {
                    rig.render(chunk, 2);
                }
            }
            assert_eq!(count, crate::engine::realtime::violations_on_this_thread());
            let at = 2 * (latency.max(other) + 123);
            assert_eq!(sounding(&out), [at]);
            assert_eq!(out[at], 1.);
        }
    }
}

#[test]
fn offline_output_pairs_dont_pass_through_the_main_inserts() {
    let mut source = instrument(&[]);
    source.capture_outputs = 0b1010;
    let result = crate::render_offline(
        &plan(125., vec![source]),
        vec![(1, 0, kit(701)), (1, 1, Box::new(Late::new(251)))],
        0..BEAT,
        RATE,
        |_| true,
    );
    assert_eq!(&result.samples[..2], &[0.125, 0.125]);
    assert_eq!(result.outputs.len(), 2);
    for (pair, output) in result.outputs {
        assert_eq!(output.len(), result.samples.len());
        let x = 0.25 * f32::from(pair);
        assert_eq!(&output[..2], &[x, -x]);
        assert_eq!(sounding(&output), [0, 1]);
    }
}

#[test]
fn offline_output_pairs_keep_hits_on_both_sides_of_a_tempo_change() {
    struct Hits([f32; MAX_BLOCK]);

    impl AudioProcessor for Hits {
        fn process(
            &mut self,
            transport: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            right: &mut [f32],
        ) {
            left.fill(0.);
            right.fill(0.);
            let block = &mut self.0[..left.len()];
            block.fill(0.);
            for at in [100, 220] {
                let offset = at - transport.continuous_samples;
                if let Ok(offset) = usize::try_from(offset)
                    && let Some(sample) = block.get_mut(offset)
                {
                    *sample = 0.5;
                }
            }
        }

        fn output_pair(&self, _: u8, left: &mut [f32], right: &mut [f32]) {
            left.copy_from_slice(&self.0[..left.len()]);
            right.iter_mut().zip(&self.0).for_each(|(r, l)| *r = -*l);
        }
    }

    let mut source = instrument(&[]);
    source.capture_outputs = 0b10;
    let mut song = plan(125., vec![source]);
    song.tempo = moss_project_model::TempoMap::new(
        Bpm::new(125.).unwrap(),
        [(128, Bpm::new(93.75).unwrap(), None)],
    );
    // The change at frame 192 falls inside the first block or inside the tail.
    for (end, latency) in [(BEAT, 0), (80, 251)] {
        let result = crate::render_offline(
            &song,
            vec![
                (TRACK, 0, Box::new(Hits([0.; MAX_BLOCK]))),
                (TRACK, 1, Box::new(Late::new(latency))),
            ],
            0..end,
            RATE,
            |_| true,
        );
        assert!(sounding(&result.samples).is_empty());
        let [(pair, output)] = result.outputs.as_slice() else {
            panic!("expected one extra pair");
        };
        assert_eq!(*pair, 1);
        assert_eq!(output.len(), result.samples.len());
        assert_eq!(sounding(output), [200, 201, 440, 441]);
        assert_eq!(&output[200..202], &[0.5, -0.5]);
        assert_eq!(&output[440..442], &[0.5, -0.5]);
        if end == 80 {
            assert_eq!(result.tail_start, 120);
            assert_eq!(output.len(), 2 * 221);
        }
    }
}

fn midi_fx_plan() -> Plan {
    midi_plan(&[(moss_project_model::MidiEffect::Arpeggiator, &[])], &[])
}

/// A plan with everything that a MIDI effect can calculate while it plays.
fn busy_midi_plan() -> Plan {
    use moss_project_model::{MidiEffect::*, StepLane};
    let mut steps = vec![(StepLane::Kind, 1, 2), (StepLane::Kind, 2, 3)];
    steps.extend([(StepLane::Hits, 0, 3), (StepLane::Pitch, 3, 12)]);
    let chord = [(4256, 60.), (4257, 2.), (4258, 40.), (4259, 4.)];
    let arpeggiator = [
        (3002, 2.),
        (3004, 60.),
        (4000, 7.),
        (4001, 5.),
        (4003, 30.),
        (4004, 90.),
        (4005, 6.),
    ];
    let transposer = [(4289, 1.), (4290, 2.), (4288, 1.)];
    let velocity = [(4320, 40.), (4321, 150.)];
    let repeater = [
        (3040, 2.),
        (3041, 10.),
        (4352, 70.),
        (4353, 80.),
        (4354, 90.),
    ];
    let randomizer = [(3050, 3.), (3052, 30.), (4385, 20.), (4386, 9.), (4387, 1.)];
    midi_plan(
        &[
            (Chord, &chord),
            (Arpeggiator, &arpeggiator),
            (Transposer, &transposer),
            (Velocity, &velocity),
            (NoteRepeater, &repeater),
            (Randomizer, &randomizer),
        ],
        &steps,
    )
}

/// Two held notes that go through these effects. The steps are for all arpeggiators.
fn midi_plan(
    effects: &[(moss_project_model::MidiEffect, &[(u16, f64)])],
    steps: &[(moss_project_model::StepLane, usize, i32)],
) -> Plan {
    use moss_project_model::{
        DrawnSteps, Editor, MidiEffect, Performance, Person, PersonId, PlayNote, TrackKind,
    };
    let mut e = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let id = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    for (effect, knobs) in effects {
        let slot = e.insert_midi_effect(id, *effect, None).unwrap();
        let knobs: Vec<_> = knobs.iter().map(|(id, v)| (*id, Some(*v))).collect();
        e.turn_knobs(slot, &knobs).unwrap();
        if *effect == MidiEffect::Arpeggiator {
            for &(lane, step, value) in steps {
                let values = [(step, value)].into();
                e.set_midi_steps(&DrawnSteps { slot, lane, values })
                    .unwrap();
            }
        }
    }
    e.set_signature(BEAT * 5 / 4, TimeSignature::new(3, 4))
        .unwrap();
    let music = Performance {
        notes: [60, 65]
            .map(|key| PlayNote {
                hold: Default::default(),
                start: 0,
                end: BEAT * 4,
                key,
                velocity: 100,
            })
            .to_vec(),
        ..Default::default()
    };
    let score = e
        .project()
        .midi_chain(id)
        .unwrap()
        .score(&music, [BEAT * 4]);
    let mut plan = notes_plan(&[]);
    plan.tracks[0].midi_fx = Some(Arc::new(score));
    plan.bars = e.project().bars().clone();
    plan.tempo = moss_project_model::TempoMap::new(
        Bpm::new(125.).unwrap(),
        [(BEAT, Bpm::new(100.).unwrap(), None)],
    );
    plan
}

#[test]
fn midi_fx_steps_follow_tempo_and_signature_and_chase_across_loop() {
    let plan = midi_fx_plan();
    for size in [1, 17, 127, 256, 511, 512] {
        let mut rig = Rig::new(plan.clone());
        rig.insert(0, Some(rig.recorder()));
        rig.send(Message::Play);
        rig.run(39000, size);
        let attacks: Vec<_> = rig.take_log().into_iter().filter(|x| x.2).collect();
        assert_eq!(
            attacks,
            [
                (0, 60, true),
                (5760, 65, true),
                (11520, 60, true),
                (17280, 65, true),
                (23040, 60, true),
                (30240, 60, true),
                (37440, 65, true)
            ]
        );
    }
    let mut rig = Rig::new(plan);
    rig.insert(0, Some(rig.recorder()));
    let start = BEAT * 3 / 8;
    rig.send(Message::Seek(start));
    rig.send(Message::Loop(Some((start, start + BEAT / 2))));
    rig.send(Message::Play);
    rig.run(2 * 11520 + 512, 311);
    rig.send(Message::Stop(0));
    rig.run(300, 100);
    let log = rig.take_log();
    for lap in [0, 11520, 23040] {
        assert!(log.contains(&(lap, 65, true)), "{log:?}");
    }
    assert_eq!(log.last(), Some(&(23552, 65, false)));
    assert_eq!(log.iter().filter(|x| x.2).count() * 2, log.len());
}

#[test]
fn midi_fx_do_not_allocate_during_changes_loops_or_stopped_input() {
    for plan in [midi_fx_plan(), busy_midi_plan()] {
        play_without_allocating(plan);
    }
}

fn play_without_allocating(plan: Plan) {
    let mut rig = Rig::new(plan.clone());
    rig.insert(0, Some(Box::new(TestSynth::new(RATE))));
    rig.listen(&[TRACK]);
    let before = crate::engine::realtime::violations_on_this_thread();
    let mut audio = [0.; 1024];
    let mut heard = false;
    for i in 0..180 {
        match i {
            1 => rig.play_live(NoteKind::On { velocity: 1. }, 74),
            36 => rig.send(Message::Play),
            50 => rig.send(Message::Loop(Some((0, BEAT)))),
            80 => rig.send(Message::Seek(BEAT / 3)),
            // Receive the new plan inside the guard, including inheritance.
            85 => rig.send(Message::Plan(Compiled::new(later_bar(), RATE))),
            90 => rig.send(Message::Plan(Compiled::new(notes_plan(&[]), RATE))),
            95 => rig.send(Message::Plan(Compiled::new(plan.clone(), RATE))),
            100 => rig.play_live(NoteKind::Off, 74),
            110 => rig.send(Message::Stop(0)),
            _ => {}
        }
        {
            let _guard = crate::engine::realtime::AudioThreadGuard::enter();
            rig.render(&mut audio, 2);
        }
        if i < 36 {
            heard |= audio.iter().any(|v| v.abs() > 0.01);
        }
    }
    assert!(heard);
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
    assert!(audio.iter().all(|v| v.abs() < 0.0001));
}

#[test]
fn wheel_is_chased_after_each_processor_reset() {
    let mut track = instrument(&[]);
    let wheel = NoteKind::Control {
        controller: 1,
        value: 1.,
    };
    track.controls = [PlanControl {
        tick: T,
        kind: wheel,
    }]
    .into();
    let mut rig = Rig::new(plan(125., vec![track]));
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Seek(10 * T));
    rig.send(Message::Play);
    rig.run(64, 64);
    assert_eq!(rig.take_events(), [(0, 0, wheel)]);
    rig.send(Message::Seek(20 * T));
    rig.run(64, 64);
    assert_eq!(rig.take_events(), [(64, 0, wheel)]);
    rig.send(Message::Stop(0));
    rig.run(64, 64);
    rig.send(Message::Play);
    rig.run(64, 64);
    assert_eq!(rig.take_events(), [(192, 0, wheel)]);
    rig.send(Message::Loop(Some((10 * T, 30 * T))));
    rig.send(Message::Seek(10 * T));
    rig.run(1000, 64);
    assert_eq!(rig.take_events().iter().filter(|e| e.2 == wheel).count(), 3);
}

fn fx_plan(
    fx: moss_project_model::MidiEffect,
    knobs: &[(u16, Option<f64>)],
    list: &[(Ticks, Ticks, u8)],
) -> Plan {
    fx_plan_at(125., fx, knobs, list)
}

fn fx_plan_at(
    bpm: f64,
    fx: moss_project_model::MidiEffect,
    knobs: &[(u16, Option<f64>)],
    list: &[(Ticks, Ticks, u8)],
) -> Plan {
    use moss_project_model::{Clock, Editor, Performance, Person, PersonId, PlayNote, TrackKind};
    let mut editor = Editor::with_session(
        Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        },
        1,
        Clock::fixed(1000),
    );
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let slot = editor.insert_midi_effect(track, fx, None).unwrap();
    editor.turn_knobs(slot, knobs).unwrap();
    editor.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
    let music = Performance {
        notes: list
            .iter()
            .map(|&(start, end, key)| PlayNote {
                hold: Default::default(),
                start,
                end,
                key,
                velocity: 100,
            })
            .collect(),
        ..Default::default()
    };
    let end = list.iter().map(|x| x.1).max();
    let score = editor
        .project()
        .midi_chain(track)
        .unwrap()
        .score(&music, end);
    let mut plan = plan(bpm, vec![instrument(list)]);
    plan.tracks[0].midi_fx = Some(Arc::new(score));
    plan
}

fn fx_rig(plan: Plan) -> Rig {
    let mut rig = Rig::new(plan);
    rig.insert(0, Some(rig.recorder()));
    rig.listen(&[TRACK]);
    rig
}

fn later_bar() -> Plan {
    let notes: Vec<_> = (0..256)
        .map(|i| (i * BEAT, i * BEAT + BEAT / 2, 36 + (i % 12) as u8))
        .collect();
    fx_plan(moss_project_model::MidiEffect::Velocity, &[], &notes)
}

#[test]
fn midi_fx_record_after_count_in_starts_at_bar_33() {
    let mut rig = fx_rig(later_bar());
    rig.send(Message::Record(128 * BEAT, 1));
    rig.run(FRAMES_PER_BEAT * 4 + 256, 311);
    assert_eq!(rig.take_log(), [((FRAMES_PER_BEAT * 4) as i64, 44, ON)]);
}

#[test]
fn midi_fx_bounce_after_lead_in_starts_at_bar_33() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Count(Arc<AtomicUsize>);
    impl AudioProcessor for Count {
        fn lead_in(&self) -> Duration {
            Duration::from_millis(1)
        }
        fn process(
            &mut self,
            _: &Transport,
            notes: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            for n in notes {
                if matches!(n.kind, NoteKind::On { .. }) {
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    let count = Arc::new(AtomicUsize::new(0));
    crate::render_offline(
        &later_bar(),
        vec![(TRACK, 0, Box::new(Count(count.clone())))],
        128 * BEAT..129 * BEAT,
        RATE,
        |_| true,
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn velocity_releases_the_old_keys_before_the_new_pedal_goes_down() {
    let song = |id, notes: &[_]| {
        let mut plan = fx_plan(moss_project_model::MidiEffect::Velocity, &[], notes);
        let track = &mut plan.tracks[0];
        track.performance = [take(id, 0, BEAT)].into();
        track.controls = [PlanControl {
            tick: 0,
            kind: PEDAL,
        }]
        .into();
        plan
    };
    for (frames, block) in [(481, 120), (482, 1)] {
        let mut rig = fx_rig(song(1, &[(0, T, 60), (0, BEAT, 62)]));
        rig.send(Message::Play);
        rig.run(frames, 120);
        assert_eq!(rig.take_log(), [(0, 60, ON), (0, 62, ON), (24, 60, OFF)]);
        rig.set_plan(song(2, &[]));
        rig.run(120, block);
        let events = rig.take_events();
        assert_eq!(events.len(), 3);
        assert!(events.iter().any(|&(_, _, kind)| kind == PEDAL_UP));
        assert!(
            events
                .iter()
                .any(|&(_, k, kind)| k == 62 && kind == NoteKind::Off)
        );
        assert_eq!(events[2].2, PEDAL);
    }
}

#[test]
fn midi_fx_follow_only_changes_the_new_voice() {
    let chord = |knobs: &[_]| {
        fx_plan(
            moss_project_model::MidiEffect::Chord,
            knobs,
            &[(0, BEAT, 60)],
        )
    };
    let mut rig = fx_rig(chord(&[]));
    rig.send(Message::Play);
    rig.run(256, 256);
    assert_eq!(rig.take_log().len(), 3);
    let mut quieter = chord(&[]);
    quieter.tracks[0].gain = 0.5;
    rig.set_plan(quieter);
    rig.run(256, 256);
    assert_eq!(rig.take_log(), []);
    rig.set_plan(chord(&[(3012, Some(3.))]));
    rig.run(256, 256);
    assert_eq!(rig.take_log(), [(512, 64, OFF), (512, 63, ON)]);
    rig.run(FRAMES_PER_BEAT, 256);
    assert_eq!(rig.take_log().len(), 3);
}

#[test]
fn midi_fx_repeater_strikes_once_per_key_and_tick() {
    let notes: Vec<_> = (0..8)
        .map(|i| (i * BEAT / 2, i * BEAT / 2 + BEAT / 4, 36))
        .collect();
    let plan = fx_plan(moss_project_model::MidiEffect::NoteRepeater, &[], &notes);
    let written = plan.tracks[0].midi_fx.as_ref().unwrap().notes();
    let mut rig = fx_rig(plan);
    rig.send(Message::Play);
    rig.run(FRAMES_PER_BEAT * 4, 257);
    let heard: Vec<_> = rig
        .take_events()
        .into_iter()
        .filter_map(|(at, key, kind)| match kind {
            NoteKind::On { velocity } => Some((at, key, (velocity * 127.).round() as u8)),
            _ => None,
        })
        .collect();
    assert_eq!(
        heard,
        written
            .iter()
            .map(|n| (n.start * 3 / 2, n.key, n.velocity))
            .collect::<Vec<_>>()
    );
}

#[test]
fn midi_fx_the_old_track_still_gets_the_release() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::Chord,
        &[],
        &[(0, BEAT, 60)],
    ));
    rig.send(Message::Play);
    rig.play_live(HIT, 72);
    rig.run(1500, 100);
    assert_eq!(rig.take_log().len(), 6);
    rig.listen(&[]);
    rig.run(100, 100);
    assert!(rig.take_log().is_empty());
    rig.play_live(NoteKind::Off, 72);
    rig.run(500, 100);
    let released: Vec<_> = rig
        .take_log()
        .into_iter()
        .map(|(_, k, on)| (k, on))
        .collect();
    assert_eq!(released, [(72, OFF), (76, OFF), (79, OFF)]);
}

#[test]
fn midi_fx_latch_and_pedal_survive_a_cycle_seek_and_knob_move() {
    for latch in [true, false] {
        let arp = |length| {
            fx_plan(
                moss_project_model::MidiEffect::Arpeggiator,
                &[
                    (3005, Some(u8::from(latch) as f64)),
                    (3003, Some(length)),
                    (3000, Some(4.)),
                ],
                &[],
            )
        };
        let mut rig = fx_rig(arp(80.));
        rig.send(Message::Loop(Some((0, BEAT))));
        rig.send(Message::Play);
        if !latch {
            rig.play_live(PEDAL, 0);
        }
        for key in [72, 60] {
            rig.play_live(HIT, key);
        }
        rig.run(2000, 100);
        for key in [72, 60] {
            rig.play_live(NoteKind::Off, key);
        }
        rig.run(FRAMES_PER_BEAT - 2000, 100);
        rig.take_log();
        for i in 0..3 {
            if i == 1 {
                rig.set_plan(arp(50.));
            }
            if i == 2 {
                rig.send(Message::Seek(0));
            }
            rig.run(FRAMES_PER_BEAT, 251);
            let strikes: Vec<_> = rig
                .take_log()
                .into_iter()
                .filter(|x| x.2)
                .map(|x| x.1)
                .collect();
            assert_eq!(strikes, [72, 60, 72, 60], "pass {i} latch {latch}");
        }
        rig.listen(&[]);
        rig.run(FRAMES_PER_BEAT, 256);
        assert_eq!(rig.take_log().is_empty(), latch);
        rig.play_live(PEDAL_UP, 0);
        rig.run(FRAMES_PER_BEAT, 256);
        rig.take_log();
        rig.run(FRAMES_PER_BEAT, 256);
        assert_eq!(rig.take_log(), []);
    }
}

/// The strikes that the keyboard gets out of an arpeggiator.
fn strikes(rig: &Rig) -> Vec<(i64, u8)> {
    let log = rig.take_log().into_iter();
    log.filter(|x| x.2).map(|x| (x.0, x.1)).collect()
}

/// A 1/16.
const LINE: i64 = FRAMES_PER_BEAT as i64 / 4;

#[test]
fn a_chord_plays_at_once_while_the_song_stands() {
    use moss_project_model::MidiEffect::Arpeggiator;
    // Also without Catch, and with a pattern that is longer than a bar.
    for knobs in [vec![], vec![(4002, Some(0.))], vec![(4001, Some(4.))]] {
        let mut rig = fx_rig(fx_plan(Arpeggiator, &knobs, &[]));
        rig.send(Message::Seek(BEAT + 1000));
        for wait in [1000, 7777] {
            rig.run(wait, 100);
            // The keyboard is a block and a millisecond late.
            let start = rig.frames as i64 + 148;
            for key in [67, 60, 64] {
                rig.play_live(HIT, key);
                rig.run(100, 100);
            }
            rig.run(2 * LINE as usize, 100);
            let heard = strikes(&rig);
            // It waits for a 1/120 of a second, in which a hand puts down its keys.
            let first = start + 400;
            assert!((first - 2..=first + 2).contains(&heard[0].0), "{heard:?}");
            let expected = [60, 64].iter().zip(0..);
            let expected = expected.map(|(key, i)| (heard[0].0 + i * LINE, *key));
            assert_eq!(heard[..2], expected.collect::<Vec<_>>());
            for key in [67, 60, 64] {
                rig.play_live(NoteKind::Off, key);
            }
            rig.run(2 * LINE as usize, 100);
            rig.take_log();
        }
    }
}

/// Whatever the tempo is, and also if the key is up again before the arpeggio begins.
#[test]
fn a_tap_plays_at_once_while_the_song_stands() {
    for bpm in [40., 60., 120., 200.] {
        for catch in [0., 48.] {
            let arp = moss_project_model::MidiEffect::Arpeggiator;
            let mut rig = fx_rig(fx_plan_at(bpm, arp, &[(4002, Some(catch))], &[]));
            rig.run(1000, 100);
            for tap in [0, 100, 300, 500, 2000] {
                let start = rig.frames as i64 + 148;
                rig.play_live(HIT, 60);
                rig.run(tap, 100);
                rig.play_live(NoteKind::Off, 60);
                rig.run(RATE as usize, 100);
                let heard = rig.take_log();
                let first = heard.first().map_or(0, |e| e.0 - start);
                assert!((398..=402).contains(&first), "{bpm} BPM, {tap}: {first}");
                let edges: Vec<_> = heard.iter().map(|e| (e.1, e.2)).collect();
                assert_eq!(edges, [(60, ON), (60, OFF)], "{bpm} BPM, {tap}");
            }
        }
    }
}

#[test]
fn a_second_tap_plays_at_once_while_the_song_stands() {
    use moss_project_model::MidiEffect::Arpeggiator;
    let knobs = [(3001, Some(1.)), (3003, Some(1.)), (4002, Some(0.))];
    let mut rig = fx_rig(fx_plan_at(120., Arpeggiator, &knobs, &[]));
    rig.run(1000, 100);
    for key in [60, 62] {
        let start = rig.frames as i64 + 148;
        rig.play_live(HIT, key);
        rig.run(800, 100);
        rig.play_live(NoteKind::Off, key);
        rig.run(400, 100);
        let heard = rig.take_log();
        let edges: Vec<_> = heard.iter().map(|e| (e.1, e.2)).collect();
        assert_eq!(edges, [(key, ON), (key, OFF)], "{heard:?}");
        assert!((398..=402).contains(&(heard[0].0 - start)), "{heard:?}");
    }
}

#[test]
fn a_count_in_keeps_its_clock() {
    use moss_project_model::MidiEffect::Arpeggiator;
    let mut rig = fx_rig(fx_plan(Arpeggiator, &[(4002, Some(0.))], &[]));
    rig.send(Message::Record(4 * BEAT, 1));
    rig.run(1000, 100);
    rig.play_live(HIT, 60);
    rig.run(3 * LINE as usize, 100);
    let heard: Vec<_> = strikes(&rig).iter().map(|x| x.0 % LINE).collect();
    assert_eq!(heard.len(), 3);
    assert!(
        heard.iter().all(|off| *off < 2 || *off > LINE - 2),
        "{heard:?}"
    );
}

#[test]
fn a_latched_arpeggio_runs_on() {
    use moss_project_model::MidiEffect::Arpeggiator;
    let mut rig = fx_rig(fx_plan(
        Arpeggiator,
        &[(3005, Some(1.)), (4002, Some(0.))],
        &[],
    ));
    rig.run(500, 100);
    rig.play_live(HIT, 60);
    rig.run(2000, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(LINE as usize, 100);
    let first = strikes(&rig)[0].0;
    rig.play_live(HIT, 72);
    rig.run(3 * LINE as usize, 100);
    let heard = strikes(&rig);
    let on_line = |x: &&(i64, u8)| (x.0 - first + 1) % LINE < 3;
    assert_eq!(heard.iter().filter(on_line).count(), heard.len());
    assert!(
        heard.len() >= 3 && heard.iter().all(|x| x.1 == 72),
        "{heard:?}"
    );
}

#[test]
fn a_knob_in_the_hand_does_not_strike_again() {
    // With Restart at Chord, the step also depends on how many there have been.
    for restart in [0., 5.] {
        let arp = |length| {
            let knobs = [(3003, Some(length)), (4001, Some(restart))];
            fx_plan(moss_project_model::MidiEffect::Arpeggiator, &knobs, &[])
        };
        let play = |is_turned: bool| {
            let mut rig = fx_rig(arp(80.));
            rig.send(Message::Play);
            // Behind the line, but soon enough to be caught.
            rig.run(400, 100);
            for key in [60, 64, 67] {
                rig.play_live(HIT, key);
            }
            for i in 0..FRAMES_PER_BEAT / 100 {
                if is_turned {
                    // Two can come before the next block.
                    rig.set_plan(arp(60. + (i % 7) as f64));
                    rig.set_plan(arp(61. + (i % 7) as f64));
                }
                rig.run(100, 100);
            }
            strikes(&rig)
        };
        let expected = play(false);
        assert_eq!(expected.len(), 5, "{expected:?}");
        assert_eq!(play(true), expected, "Restart {restart}");
    }
}

#[test]
fn a_playing_arp_step_keeps_its_length_under_a_knob() {
    use moss_project_model::MidiEffect::Arpeggiator;

    for (playing, live) in [(false, true), (true, true), (true, false)] {
        let notes = [(0, BEAT, 60)];
        let list = if live { &[][..] } else { &notes[..] };
        let plan = |length| fx_plan(Arpeggiator, &[(3003, Some(length))], list);
        let hear = |turn| {
            let mut rig = fx_rig(plan(80.));
            if playing {
                rig.send(Message::Play);
            }
            if live {
                rig.play_live(HIT, 60);
            }
            rig.run(2000, 100);
            if turn {
                rig.set_plan(plan(50.));
                rig.set_plan(plan(20.));
            }
            rig.run(2 * LINE as usize - 2000, 100);
            rig.take_log()
        };
        let before = hear(false);
        let after = hear(true);
        assert_eq!(before.len(), 4, "{playing} {live}: {before:?}");
        assert_eq!(after.len(), 4, "{playing} {live}: {after:?}");
        assert_eq!(after[..3], before[..3]);
        assert_eq!((after[3].1, after[3].2), (60, OFF));
        assert!(after[3].0.abs_diff(after[2].0 + LINE / 5) <= 1);
    }
}

#[test]
fn queued_echoes_keep_their_strikes_and_releases_under_a_knob() {
    use moss_project_model::MidiEffect::NoteRepeater;

    let plan = |pitch| fx_plan(NoteRepeater, &[(3043, Some(pitch))], &[]);
    for (playing, lift) in [(false, 1500usize), (true, 1500), (true, 2500)] {
        let hear = |turn| {
            let mut rig = fx_rig(plan(4.));
            if playing {
                rig.send(Message::Play);
            }
            rig.play_live(HIT, 60);
            rig.run(lift.min(2000), 100);
            if lift < 2000 {
                rig.play_live(NoteKind::Off, 60);
                rig.run(2000 - lift, 100);
            }
            if turn {
                rig.set_plan(plan(-4.));
            }
            if lift > 2000 {
                rig.run(lift - 2000, 100);
                rig.play_live(NoteKind::Off, 60);
            }
            rig.run(2 * FRAMES_PER_BEAT, 100);
            rig.take_log()
        };
        let before = hear(false);
        assert_eq!(before.len(), 8, "{playing} {lift}: {before:?}");
        assert_eq!(hear(true), before, "{playing} {lift}");
    }
}

#[test]
fn turning_length_or_legato_during_a_rest_does_not_strike_the_old_step() {
    use moss_project_model::MidiEffect::Arpeggiator;

    let notes = [(0, 4 * BEAT, 60)];
    let plan = |length, legato| {
        fx_plan(
            Arpeggiator,
            &[(3003, Some(length)), (4003, Some(legato))],
            &notes,
        )
    };
    let hear = |turn| {
        let mut rig = fx_rig(plan(40., 0.));
        rig.send(Message::Play);
        let rest = (3 * LINE / 4) as usize;
        rig.run(rest, 100);
        if let Some((length, legato)) = turn {
            rig.set_plan(plan(length, legato));
        }
        rig.run(4 * FRAMES_PER_BEAT - rest, 100);
        strikes(&rig)
    };
    let before = hear(None);
    assert_eq!(before.len(), 16, "{before:?}");
    for turn in [(100., 0.), (40., 100.)] {
        assert_eq!(hear(Some(turn)), before, "{turn:?}");
    }
}

#[test]
fn a_faster_arp_rate_moves_the_next_step_without_shortening_this_one() {
    use moss_project_model::MidiEffect::Arpeggiator;

    let plan = |rate| {
        fx_plan(
            Arpeggiator,
            &[(3001, Some(rate)), (3003, Some(20.))],
            &[(0, 4 * BEAT, 60)],
        )
    };
    let mut rig = fx_rig(plan(1.));
    rig.send(Message::Play);
    rig.run((LINE / 2) as usize, 100);
    rig.set_plan(plan(7.));
    rig.run((LINE / 2 + 100) as usize, 100);
    assert_eq!(
        rig.take_log(),
        [(0, 60, ON), (LINE * 4 / 5, 60, OFF), (LINE, 60, ON)]
    );
}

#[test]
fn an_arp_knob_edit_does_not_hide_a_seek_or_a_note_edit() {
    use moss_project_model::MidiEffect::Arpeggiator;

    let plan = |length, key| fx_plan(Arpeggiator, &[(3003, Some(length))], &[(0, 4 * BEAT, key)]);
    for seek in [false, true] {
        let mut rig = fx_rig(plan(40., 60));
        rig.send(Message::Play);
        let rest = 3 * LINE / 4;
        rig.run(rest as usize, 100);
        assert_eq!(strikes(&rig), [(0, 60)]);
        let key = if seek { 60 } else { 62 };
        rig.set_plan(plan(100., key));
        if seek {
            rig.send(Message::Seek(2 * BEAT + BEAT / 8));
        }
        rig.run(100, 100);
        assert_eq!(strikes(&rig), [(rest, key)], "seek {seek}");
    }
}

#[test]
fn an_arp_knob_does_not_strike_a_note_silenced_by_all_sound_off() {
    use moss_project_model::MidiEffect::Arpeggiator;

    let notes = [(0, BEAT, 60), (BEAT, 2 * BEAT, 62)];
    let plan = |length| fx_plan(Arpeggiator, &[(3003, Some(length))], &notes);
    let mut rig = fx_rig(plan(80.));
    rig.send(Message::Play);
    rig.run(2000, 100);
    assert_eq!(rig.take_log(), [(0, 60, ON)]);

    rig.play_live(
        NoteKind::Control {
            controller: 120,
            value: 0.,
        },
        0,
    );
    rig.run(1000, 100);
    let released = rig.take_log();
    assert_eq!(released.len(), 1);
    assert_eq!((released[0].1, released[0].2), (60, OFF));

    rig.set_plan(plan(100.));
    rig.run(FRAMES_PER_BEAT - 3000, 100);
    assert_eq!(rig.take_log(), []);
    rig.run(100, 100);
    assert_eq!(rig.take_log(), [(FRAMES_PER_BEAT as i64, 62, ON)]);
}

#[test]
fn a_song_key_edit_updates_a_sounding_arpeggio() {
    use moss_project_model::{
        Editor, KeySignature, MidiEffect, Performance, Person, PersonId, PlayNote, TrackKind,
    };

    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    editor
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let transpose = editor
        .insert_midi_effect(track, MidiEffect::Transposer, None)
        .unwrap();
    editor.turn_knobs(transpose, &[(4289, Some(1.))]).unwrap();
    let compile = |editor: &Editor| {
        let music = Performance {
            notes: vec![PlayNote {
                hold: Default::default(),
                start: 0,
                end: BEAT,
                key: 64,
                velocity: 100,
            }],
            ..Default::default()
        };
        let chain = editor.project().midi_chain(track).unwrap();
        let mut plan = notes_plan(&[(0, BEAT, 64)]);
        plan.tracks[0].midi_fx = Some(Arc::new(chain.score(&music, [BEAT])));
        plan
    };
    let mut rig = fx_rig(compile(&editor));
    rig.send(Message::Play);
    rig.run(2000, 100);
    assert_eq!(rig.take_log(), [(0, 64, ON)]);

    editor.set_key(0, KeySignature::parse("Db"), false).unwrap();
    rig.set_plan(compile(&editor));
    rig.run(100, 100);
    assert_eq!(rig.take_log(), [(2000, 64, OFF), (2000, 63, ON)]);

    editor.turn_knobs(transpose, &[(4289, Some(0.))]).unwrap();
    rig.set_plan(compile(&editor));
    rig.run((LINE - 2000) as usize, 100);
    assert_eq!(rig.take_log(), [(LINE * 4 / 5, 63, OFF), (LINE, 64, ON)]);
}

#[test]
fn a_chord_knob_before_an_arpeggiator_changes_the_held_chord() {
    use moss_project_model::{
        Editor, MidiEffect, Performance, Person, PersonId, PlayNote, TrackKind,
    };

    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let chord = editor
        .insert_midi_effect(track, MidiEffect::Chord, None)
        .unwrap();
    editor
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let compile = |editor: &Editor, is_live: bool| {
        let held = PlayNote {
            hold: Default::default(),
            start: 0,
            end: 4 * BEAT,
            key: 60,
            velocity: 100,
        };
        let music = Performance {
            notes: if is_live { vec![] } else { vec![held] },
            ..Default::default()
        };
        let chain = editor.project().midi_chain(track).unwrap();
        let mut plan = notes_plan(&[]);
        plan.tracks[0].midi_fx = Some(Arc::new(chain.score(&music, [4 * BEAT])));
        plan
    };
    let cases = [None, Some(0.), Some(100.)].map(|chance| [(chance, false), (chance, true)]);
    let mut repeater = None;
    for (chance, is_live) in cases.into_iter().flatten() {
        if let Some(chance) = chance {
            let slot = *repeater.get_or_insert_with(|| {
                let first = Some(0);
                (editor.insert_midi_effect(track, MidiEffect::NoteRepeater, first)).unwrap()
            });
            editor.turn_knobs(slot, &[(4354, Some(chance))]).unwrap();
        }
        editor.turn_knobs(chord, &[(3012, Some(4.))]).unwrap();
        let mut rig = fx_rig(compile(&editor, is_live));
        rig.send(Message::Play);
        if is_live {
            rig.play_live(HIT, 60);
        }
        rig.run(FRAMES_PER_BEAT, 100);
        let has = |rig: &Rig, key| strikes(rig).iter().any(|&(_, k)| k == key);
        assert!(has(&rig, 64), "{chance:?}, live {is_live}");

        editor.turn_knobs(chord, &[(3012, Some(3.))]).unwrap();
        rig.set_plan(compile(&editor, is_live));
        rig.run(FRAMES_PER_BEAT, 100);
        let after = strikes(&rig);
        assert!(after.iter().any(|&(_, key)| key == 63), "{after:?}");
        assert!(after.iter().all(|&(_, key)| key != 64), "{after:?}");
    }
}

#[test]
fn a_time_signature_edit_updates_the_gate_at_the_new_bar_line() {
    use moss_project_model::{
        Editor, MidiEffect, Performance, Person, PersonId, PlayNote, TrackKind,
    };

    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    editor
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let compile = |editor: &Editor| {
        let music = Performance {
            notes: vec![PlayNote {
                hold: Default::default(),
                start: 0,
                end: BEAT,
                key: 60,
                velocity: 100,
            }],
            ..Default::default()
        };
        let chain = editor.project().midi_chain(track).unwrap();
        let mut plan = notes_plan(&[(0, BEAT, 60)]);
        plan.bars = editor.project().bars().clone();
        plan.tracks[0].midi_fx = Some(Arc::new(chain.score(&music, [BEAT])));
        plan
    };
    let mut rig = fx_rig(compile(&editor));
    rig.send(Message::Play);
    rig.run(2000, 100);
    assert_eq!(rig.take_log(), [(0, 60, ON)]);

    editor
        .set_signature(BEAT / 8, TimeSignature::new(3, 4))
        .unwrap();
    rig.set_plan(compile(&editor));
    rig.run(500, 100);
    assert_eq!(rig.take_log(), [(LINE * 2 / 5, 60, OFF)]);
}

#[test]
fn moving_identical_effects_discards_echoes_from_the_old_order() {
    use moss_project_model::{
        Editor, MidiEffect::NoteRepeater, Performance, Person, PersonId, TrackKind,
    };

    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let first = editor
        .insert_midi_effect(track, NoteRepeater, None)
        .unwrap();
    let second = editor
        .insert_midi_effect(track, NoteRepeater, None)
        .unwrap();
    assert_eq!(editor.project().midi_slots(track)[0].id, first);
    let compile = |editor: &Editor| {
        let chain = editor.project().midi_chain(track).unwrap();
        let mut plan = notes_plan(&[]);
        plan.tracks[0].midi_fx = Some(Arc::new(chain.score(&Performance::default(), None)));
        plan
    };
    let mut rig = fx_rig(compile(&editor));
    rig.send(Message::Play);
    rig.play_live(HIT, 60);
    rig.run(1500, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(500, 100);
    assert_eq!(strikes(&rig).len(), 1);
    editor.move_slot(second, track, 0).unwrap();
    assert_eq!(editor.project().midi_slots(track)[0].id, second);
    rig.set_plan(compile(&editor));
    rig.run(4 * FRAMES_PER_BEAT, 100);
    assert_eq!(rig.take_log(), []);
}

#[test]
fn midi_fx_latched_keyboard_outlives_region_end() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::Arpeggiator,
        &[(3005, Some(1.))],
        &[(0, BEAT, 40)],
    ));
    rig.send(Message::Play);
    rig.play_live(HIT, 72);
    rig.run(2000, 100);
    rig.play_live(NoteKind::Off, 72);
    rig.run(FRAMES_PER_BEAT - 2000, 100);
    rig.take_log();
    rig.run(FRAMES_PER_BEAT, 100);
    assert_eq!(
        rig.take_log()
            .into_iter()
            .filter(|x| x.2)
            .map(|x| x.1)
            .collect::<Vec<_>>(),
        [72; 4]
    );
}

#[test]
fn midi_fx_pedal_changes_hands_with_the_arpeggiator() {
    use moss_project_model::MidiEffect::*;
    let mut rig = fx_rig(fx_plan(Chord, &[], &[]));
    rig.play_live(PEDAL, 0);
    rig.run(1000, 100);
    assert_eq!(rig.take_events()[0].2, PEDAL);
    rig.set_plan(fx_plan(Arpeggiator, &[], &[]));
    rig.run(100, 100);
    assert_eq!(rig.take_events(), [(1000, 0, PEDAL_UP)]);
    rig.set_plan(fx_plan(Chord, &[], &[]));
    rig.run(100, 100);
    assert_eq!(rig.take_events(), [(1100, 0, PEDAL)]);
    rig.play_live(PEDAL_UP, 0);
    rig.run(1000, 100);
    rig.set_plan(fx_plan(Arpeggiator, &[], &[]));
    rig.play_live(HIT, 60);
    rig.run(1000, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(FRAMES_PER_BEAT, 256);
    rig.take_log();
    rig.run(FRAMES_PER_BEAT, 256);
    assert_eq!(rig.take_log(), []);
}

#[test]
fn midi_fx_bypassing_the_last_insert_keeps_both_players_and_controllers() {
    use moss_project_model::MidiEffect::*;
    let list = [(0, BEAT, 60)];
    let mut rig = fx_rig(notes_plan(&list));
    rig.send(Message::Play);
    rig.play_live(HIT, 72);
    rig.play_live(PEDAL, 0);
    let wheel = NoteKind::Control {
        controller: 1,
        value: 0.7,
    };
    rig.play_live(wheel, 0);
    rig.play_live(NoteKind::PitchBend(0.2), 0);
    rig.run(1500, 100);
    rig.take_events();
    rig.set_plan(fx_plan(Chord, &[], &list));
    rig.run(300, 100);
    assert_eq!(
        rig.take_log(),
        [
            (1500, 64, ON),
            (1500, 67, ON),
            (1500, 76, ON),
            (1500, 79, ON)
        ]
    );
    rig.set_plan(notes_plan(&list));
    rig.run(300, 100);
    assert_eq!(
        rig.take_events(),
        [64, 67, 76, 79].map(|k| (1800, k, NoteKind::Off))
    );
    rig.play_live(NoteKind::Off, 72);
    rig.play_live(PEDAL_UP, 0);
    rig.run(FRAMES_PER_BEAT, 100);
    let events: Vec<_> = rig
        .take_events()
        .into_iter()
        .map(|(_, k, v)| (k, v))
        .collect();
    assert_eq!(
        events,
        [(72, NoteKind::Off), (0, PEDAL_UP), (60, NoteKind::Off)]
    );
}

#[test]
fn midi_fx_live_delays_keep_their_remaining_time_across_a_jump() {
    use moss_project_model::MidiEffect::*;
    let mut rig = fx_rig(fx_plan(NoteRepeater, &[], &[]));
    rig.send(Message::Play);
    rig.play_live(HIT, 72);
    rig.run(1500, 100);
    rig.play_live(NoteKind::Off, 72);
    rig.run(1500, 100);
    let original = rig.take_log();
    assert_eq!(original.len(), 2);
    rig.send(Message::Seek(5 * BEAT));
    rig.run(FRAMES_PER_BEAT * 2, 200);
    let heard = rig.take_log();
    assert_eq!(heard.len(), 6);
    for (i, pair) in heard.as_chunks::<2>().0.iter().enumerate() {
        for (j, &(frame, key, on)) in pair.iter().enumerate() {
            assert_eq!(
                (frame, key, on),
                (original[j].0 + (i as i64 + 1) * 11520, 72, j == 0)
            );
        }
    }
}

#[test]
fn midi_fx_controller_edits_chase_wheel_bend_and_pedal() {
    use moss_project_model::MidiEffect::*;
    let plan = |effect| {
        let mut plan = fx_plan(effect, &[], &[]);
        plan.tracks[0].controls = [
            PEDAL,
            NoteKind::PitchBend(0.2),
            NoteKind::Control {
                controller: 1,
                value: 0.5,
            },
        ]
        .map(|kind| PlanControl { tick: 0, kind })
        .into();
        plan
    };
    let mut rig = fx_rig(plan(Chord));
    rig.send(Message::Play);
    rig.run(300, 100);
    assert_eq!(rig.take_events().len(), 3);
    rig.set_plan(plan(Arpeggiator));
    rig.run(300, 100);
    assert_eq!(rig.take_events(), [(300, 0, PEDAL_UP)]);
    rig.set_plan(plan(Chord));
    rig.run(300, 100);
    assert_eq!(rig.take_events(), [(600, 0, PEDAL)]);
    rig.set_plan(fx_plan(Velocity, &[], &[]));
    rig.run(300, 100);
    let events = rig.take_events();
    for kind in [
        PEDAL_UP,
        NoteKind::PitchBend(0.),
        NoteKind::Control {
            controller: 1,
            value: 0.,
        },
    ] {
        assert!(events.contains(&(900, 0, kind)), "{events:?}");
    }
}

#[test]
fn midi_fx_equal_score_keeps_an_echo_after_the_key_is_up() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Strikes(Arc<AtomicUsize>);
    impl AudioProcessor for Strikes {
        fn process(
            &mut self,
            _: &Transport,
            notes: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            self.0.fetch_add(
                notes
                    .iter()
                    .filter(|n| matches!(n.kind, NoteKind::On { .. }))
                    .count(),
                Ordering::Relaxed,
            );
        }
    }
    let plan = || fx_plan(moss_project_model::MidiEffect::NoteRepeater, &[], &[]);
    let mut engine = crate::Engine::offline(plan(), RATE);
    let strikes = Arc::new(AtomicUsize::new(0));
    engine.set_processor(TRACK, 0, Some(Box::new(Strikes(strikes.clone()))));
    engine.set_live_track(Some(TRACK));
    engine.play();
    let input = engine.live_input();
    assert!(input.push(0, HIT, 60));
    engine.advance(Duration::from_millis(40));
    assert!(input.push(0, NoteKind::Off, 60));
    engine.advance(Duration::from_millis(40));
    assert_eq!(strikes.load(Ordering::Relaxed), 1);
    let mut quieter = plan();
    quieter.tracks[0].gain = 0.5;
    engine.set_plan(quieter);
    engine.advance(Duration::from_secs(1));
    assert_eq!(strikes.load(Ordering::Relaxed), 4);
}

#[test]
fn midi_fx_live_all_sound_off_stops_latch_and_queued_repeats() {
    for effect in [
        moss_project_model::MidiEffect::Arpeggiator,
        moss_project_model::MidiEffect::NoteRepeater,
    ] {
        let knobs = if effect == moss_project_model::MidiEffect::Arpeggiator {
            &[(3005, Some(1.))][..]
        } else {
            &[]
        };
        let mut rig = fx_rig(fx_plan(effect, knobs, &[]));
        rig.send(Message::Play);
        rig.play_live(HIT, 60);
        rig.run(7000, 100);
        assert!(rig.take_log().iter().any(|x| x.2));
        rig.play_live(
            NoteKind::Control {
                controller: 120,
                value: 0.,
            },
            0,
        );
        rig.run(1800, 100);
        rig.take_log();
        rig.run(FRAMES_PER_BEAT * 2, 256);
        assert_eq!(rig.take_log(), []);
    }
}

fn attacks(rig: &Rig) -> Vec<(i64, u8)> {
    rig.take_log()
        .into_iter()
        .filter(|x| x.2)
        .map(|(t, k, _)| (t, k))
        .collect()
}

#[test]
fn midi_fx_full_length_arp_strikes_the_first_step_of_every_lap() {
    for chord in [&[60][..], &[60, 64, 67]] {
        let mut rig = fx_rig(fx_plan(
            moss_project_model::MidiEffect::Arpeggiator,
            // Without Catch, so the keys are too late for the first line.
            &[(3003, Some(100.)), (4002, Some(0.))],
            &[],
        ));
        rig.send(Message::Loop(Some((0, 4 * BEAT))));
        rig.send(Message::Play);
        for &key in chord {
            rig.play_live(HIT, key);
        }
        rig.run(12 * FRAMES_PER_BEAT, 256);
        let expected: Vec<_> = (1..48)
            .map(|i| (i * 5760, chord[(i as usize % 16) % chord.len()]))
            .collect();
        assert_eq!(attacks(&rig), expected);
    }
}

#[test]
fn midi_fx_play_strikes_the_downbeat_during_a_gate() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::Arpeggiator,
        &[],
        &[],
    ));
    rig.play_live(HIT, 60);
    rig.run(7000, 100);
    rig.send(Message::Play);
    rig.run(FRAMES_PER_BEAT / 2, 100);
    // While the song stands, it begins with its key: 148 frames for the way from the
    // keyboard, and 400 in which other keys can join.
    assert_eq!(
        attacks(&rig),
        [(549, 60), (6309, 60), (7000, 60), (12760, 60)]
    );
}

#[test]
fn midi_fx_region_strikes_a_held_key_at_the_cycle_start() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::Velocity,
        &[],
        &[(0, BEAT / 4, 60)],
    ));
    rig.send(Message::Loop(Some((0, BEAT))));
    rig.send(Message::Play);
    rig.run(FRAMES_PER_BEAT / 2, 256);
    rig.play_live(HIT, 60);
    rig.run(FRAMES_PER_BEAT / 2, 256);
    rig.take_log();
    rig.run(2 * FRAMES_PER_BEAT, 256);
    let hit = NoteKind::On {
        velocity: 100. / 127.,
    };
    assert_eq!(
        rig.take_events(),
        [
            (23040, 60, NoteKind::Off),
            (23040, 60, hit),
            (46080, 60, NoteKind::Off),
            (46080, 60, hit)
        ]
    );
}

fn tap_chord(rig: &mut Rig, keys: [u8; 3]) {
    for key in keys {
        rig.play_live(HIT, key);
    }
    rig.run(2000, 100);
    for key in keys {
        rig.play_live(NoteKind::Off, key);
    }
}

#[test]
fn midi_fx_latch_and_pedal_keep_a_key_after_the_region_lets_go() {
    for latch in [true, false] {
        let mut rig = fx_rig(fx_plan(
            moss_project_model::MidiEffect::Arpeggiator,
            &[(3005, Some(u8::from(latch).into()))],
            &[(2 * BEAT, 3 * BEAT, 60)],
        ));
        rig.send(Message::Play);
        if !latch {
            rig.play_live(PEDAL, 0);
        }
        tap_chord(&mut rig, [60, 64, 67]);
        rig.run(3 * FRAMES_PER_BEAT - 2000, 100);
        rig.take_log();
        rig.run(FRAMES_PER_BEAT, 100);
        assert_eq!(
            attacks(&rig).into_iter().map(|x| x.1).collect::<Vec<_>>(),
            [60, 64, 67, 60],
            "latch {latch}"
        );
    }
}

#[test]
fn midi_fx_far_edits_keep_the_live_gate_pitch_and_echoes() {
    use moss_project_model::MidiEffect::*;
    for (fx, knobs, edit, released) in [
        (NoteRepeater, &[][..], 4 * FRAMES_PER_BEAT, false),
        (NoteRepeater, &[], 3000, true),
        (Arpeggiator, &[], 7000, false),
        (Randomizer, &[(3050, Some(12.))], 7000, false),
    ] {
        let plan = |at| fx_plan(fx, knobs, &[(at, at + BEAT, 40)]);
        let play = |change| {
            let mut rig = fx_rig(plan(100 * BEAT));
            rig.send(Message::Play);
            rig.play_live(HIT, 60);
            rig.run(1500, 100);
            if released {
                rig.play_live(NoteKind::Off, 60);
            }
            rig.run(edit - 1500, 256);
            if change {
                rig.set_plan(plan(101 * BEAT));
            }
            rig.run(4 * FRAMES_PER_BEAT, 256);
            rig.take_events()
        };
        assert_eq!(play(true), play(false), "{fx:?} released {released}");
    }
}

#[test]
fn midi_fx_a_new_live_chord_replaces_only_the_live_latch() {
    let plan = |at| {
        fx_plan(
            moss_project_model::MidiEffect::Arpeggiator,
            &[(3005, Some(1.))],
            &[(0, 16 * BEAT, 36), (at, at + BEAT, 30)],
        )
    };
    let mut rig = fx_rig(plan(100 * BEAT));
    rig.send(Message::Play);
    tap_chord(&mut rig, [60, 64, 67]);
    rig.run(FRAMES_PER_BEAT, 100);
    tap_chord(&mut rig, [65, 69, 72]);
    rig.run(FRAMES_PER_BEAT - 4000, 100);
    rig.take_log();
    for edit in [false, true] {
        if edit {
            rig.set_plan(plan(101 * BEAT));
        }
        rig.run(FRAMES_PER_BEAT, 100);
        assert_eq!(
            attacks(&rig).into_iter().map(|x| x.1).collect::<Vec<_>>(),
            [36, 65, 69, 72]
        );
    }
}

fn assert_released(log: &[(i64, u8, bool)]) {
    let mut held = 0u128;
    for &(frame, k, on) in log {
        let bit = 1u128 << k;
        assert_eq!(held & bit == 0, on, "frame {frame}, key {k}");
        held ^= bit;
    }
    assert_eq!(
        held,
        0,
        "last events {:?}",
        &log[log.len().saturating_sub(8)..]
    );
}

#[test]
fn midi_fx_a_jump_into_a_shared_key_keeps_both_release_mappings() {
    use moss_project_model::MidiEffect::*;
    let l = 4 * BEAT;
    let list = [
        (l - BEAT / 2, l + 7 * BEAT / 2, 60),
        (39 * BEAT, 40 * BEAT, 30),
    ];
    for (fx, knobs) in [
        (Chord, &[][..]),
        (NoteRepeater, &[]),
        (Randomizer, &[(3050, Some(12.))]),
    ] {
        let mut rig = fx_rig(fx_plan(fx, knobs, &list));
        rig.send(Message::Loop(Some((l, l + 8 * BEAT))));
        rig.send(Message::Seek(l));
        rig.send(Message::Play);
        rig.run(6 * FRAMES_PER_BEAT, 256);
        rig.play_live(HIT, 60);
        rig.run(4 * FRAMES_PER_BEAT, 256);
        rig.play_live(NoteKind::Off, 60);
        rig.send(Message::Loop(None));
        // Both notes and their echoes end well before the region ends.
        rig.run(10 * FRAMES_PER_BEAT, 256);
        assert_released(&rig.take_log());
    }
}

// Unlike Recorder this can run inside the allocation guard.
struct MidiLog(Producer<(i64, u8, NoteKind)>);

impl AudioProcessor for MidiLog {
    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        for n in notes {
            let at = transport.continuous_samples + i64::from(n.offset);
            self.0.push((at, n.key, n.kind)).unwrap();
        }
    }
}

fn random_midi_run(
    fx: moss_project_model::MidiEffect,
    mut seed: u64,
    live: bool,
    edit: bool,
) -> Vec<(i64, u8, NoteKind)> {
    use moss_project_model::MidiEffect::*;
    let latch = fx == Arpeggiator && seed & 1 != 0;
    let knobs = match fx {
        Arpeggiator => &[(3005, Some(u8::from(latch).into())), (3003, Some(100.))][..],
        Randomizer => &[(3050, Some(12.)), (3052, Some(140.))],
        Transposer => &[(3020, Some(7.))],
        _ => &[],
    };
    let mut random = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % n
    };
    let mut notes = Vec::new();
    for i in 0..16 {
        let t = i * BEAT / 4;
        notes.push((
            t,
            t + (random(5) as i64 + 1) * BEAT / 8,
            60 + random(6) as u8,
        ));
    }
    let plans = [100, 101].map(|at| {
        let mut list = notes.clone();
        list.push((at * BEAT, (at + 1) * BEAT, 42));
        fx_plan(fx, knobs, &list)
    });
    let (tx, mut rx) = RingBuffer::new(8192);
    let mut rig = Rig::new(plans[0].clone());
    rig.insert(0, Some(Box::new(MidiLog(tx))));
    rig.listen(&[TRACK]);
    rig.send(Message::Loop(Some((BEAT / 2, 7 * BEAT / 2))));
    rig.send(Message::Play);
    let before = crate::engine::realtime::violations_on_this_thread();
    let mut audio = [0.; 2048];
    let mut render = |rig: &mut Rig, frames| {
        let _guard = crate::engine::realtime::AudioThreadGuard::enter();
        rig.render(&mut audio[..frames * 2], 2);
    };
    let mut pedal = false;
    let mut plan = 0;
    let stride = random(512) as usize * 2 + 1;
    for i in 0..1024 {
        let action = random(40);
        let key = 60 + random(6) as u8;
        if live {
            match action {
                0 => {
                    pedal = !pedal;
                    rig.play_live(if pedal { PEDAL } else { PEDAL_UP }, 0);
                }
                1..=4 => rig.play_live(HIT, key),
                5..=9 => rig.play_live(NoteKind::Off, key),
                _ => {}
            }
        }
        if action == 10 {
            if edit {
                plan ^= 1;
                rig.send(Message::Plan(Compiled::new(plans[plan].clone(), RATE)));
            }
        } else if i % 197 == 196 {
            rig.send(Message::Seek(random(3 * BEAT as u64) as i64 + BEAT / 2));
        }
        // An odd stride visits every callback size from 1 through 1024.
        render(&mut rig, 1 + i * stride % 1024);
        while rig.garbage.pop().is_ok() {}
    }
    rig.send(Message::Loop(None));
    for key in 60..66 {
        rig.play_live(NoteKind::Off, key);
    }
    rig.play_live(PEDAL_UP, 0);
    // Let all gates and repeats expire, still far from the region end.
    for _ in 0..160 {
        render(&mut rig, 1024);
    }
    if latch {
        rig.send(Message::Stop(0));
        render(&mut rig, 1024);
    }
    let mut events = Vec::new();
    let mut log = Vec::new();
    while let Ok((frame, k, kind)) = rx.pop() {
        events.push((frame, k, kind));
        match kind {
            NoteKind::On { .. } => log.push((frame, k, ON)),
            NoteKind::Off => log.push((frame, k, OFF)),
            _ => {}
        }
    }
    if !latch {
        // Even a balanced pair here would be an unexpected late echo.
        assert!(
            log.iter()
                .all(|e| e.0 < rig.frames as i64 - FRAMES_PER_BEAT as i64)
        );
    }
    assert!(!log.is_empty());
    assert_released(&log);
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
    events
}

#[test]
fn midi_fx_random_performances_balance_and_ignore_distant_edits() {
    for fx in moss_project_model::MidiEffect::ALL {
        for seed in [17, 1047290] {
            for live in [false, true] {
                let run = |edit| random_midi_run(fx, seed, live, edit);
                assert_eq!(run(true), run(false), "{fx:?} seed {seed} live {live}");
            }
        }
    }
}

#[test]
fn midi_fx_editing_an_earlier_note_does_not_add_a_second_arp_step() {
    let plan = |key| {
        fx_plan(
            moss_project_model::MidiEffect::Arpeggiator,
            &[],
            &[(0, BEAT, key), (100 * BEAT, 104 * BEAT, 48)],
        )
    };
    let mut rig = fx_rig(plan(30));
    rig.send(Message::Seek(100 * BEAT));
    rig.send(Message::Play);
    rig.play_live(HIT, 60);
    rig.run(7000, 100);
    rig.set_plan(plan(31));
    rig.run(4000, 100);
    assert_eq!(
        rig.take_log(),
        [
            (0, 48, ON),
            (4608, 48, OFF),
            (5760, 60, ON),
            (10368, 60, OFF)
        ]
    );
}

#[test]
fn midi_fx_editing_a_sounding_region_preserves_the_live_release() {
    let plan = |key| {
        fx_plan(
            moss_project_model::MidiEffect::Velocity,
            &[],
            &[(0, BEAT, key)],
        )
    };
    let mut rig = fx_rig(plan(60));
    rig.send(Message::Play);
    rig.play_live(HIT, 60);
    rig.run(1500, 100);
    rig.take_log();
    rig.set_plan(plan(48));
    rig.run(300, 100);
    assert_eq!(rig.take_log(), [(1500, 48, ON)]);
    rig.play_live(NoteKind::Off, 60);
    rig.run(FRAMES_PER_BEAT, 100);
    assert_eq!(rig.take_log(), [(1948, 60, OFF), (23040, 48, OFF)]);
}

#[test]
fn midi_fx_the_live_pedal_does_not_hold_a_region_key() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::Arpeggiator,
        &[],
        &[(0, BEAT, 36), (3 * BEAT, 4 * BEAT, 40)],
    ));
    rig.send(Message::Play);
    rig.play_live(PEDAL, 0);
    rig.play_live(HIT, 60);
    rig.run(2000, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(FRAMES_PER_BEAT - 2000, 100);
    rig.take_log();
    rig.run(FRAMES_PER_BEAT, 100);
    assert_eq!(
        attacks(&rig).into_iter().map(|x| x.1).collect::<Vec<_>>(),
        [60; 4]
    );
}

#[test]
fn midi_fx_only_the_live_echoes_cross_the_region_end() {
    let mut rig = fx_rig(fx_plan(
        moss_project_model::MidiEffect::NoteRepeater,
        &[],
        &[(0, BEAT / 4, 60)],
    ));
    rig.send(Message::Play);
    rig.play_live(HIT, 60);
    rig.run(1500, 100);
    rig.play_live(NoteKind::Off, 60);
    rig.run(FRAMES_PER_BEAT / 4 - 1500, 100);
    rig.take_log();
    rig.run(2 * FRAMES_PER_BEAT, 100);
    assert_eq!(attacks(&rig), [(11668, 60), (23188, 60), (34708, 60)]);
}

#[test]
fn sampler_panel_replaces_and_fades_without_live_notes() {
    let mut rig = Rig::new(plan(120., vec![]));
    let player = |v| {
        Message::Preview(effect(move |l, r| {
            l.fill(v);
            r.fill(v);
        }))
    };
    rig.send(player(0.25));
    let a = rig.run_left(512, 128);
    assert_eq!(a[511], 0.25);
    rig.send(player(-0.125));
    let b = rig.run_left(1024, 128);
    assert!(b[0] > -0.125 && b[0] < 0.25);
    assert_eq!(b[1023], -0.125);
    rig.send(Message::Stop(0));
    let c = rig.run_left(1024, 128);
    assert_eq!(c[0], -0.125);
    assert_eq!(c[1023], 0.);
    assert!(rig.take_events().is_empty());
}

/// The keys that are still down at the end of the log.
fn left_down(rig: &Rig) -> Vec<u8> {
    let mut down = std::collections::BTreeSet::new();
    for (_, key, is_on) in rig.take_log() {
        if is_on {
            down.insert(key);
        } else {
            down.remove(&key);
        }
    }
    down.into_iter().collect()
}

#[test]
fn a_strummed_chord_ends_after_every_jump() {
    use moss_project_model::MidiEffect::Chord;
    for strum in [0., 36., 480., 960.] {
        for to in [0, 8 * BEAT, 100 * BEAT] {
            for stands in [false, true] {
                let mut rig = fx_rig(fx_plan(Chord, &[(4256, Some(strum))], &[]));
                rig.send(Message::Seek(4 * BEAT));
                if !stands {
                    rig.send(Message::Play);
                }
                rig.run(1024, 64);
                rig.play_live(HIT, 60);
                rig.run(1024, 64);
                // Before the last string has come.
                rig.send(Message::Seek(to));
                rig.send(Message::Play);
                rig.run(1024, 64);
                rig.play_live(NoteKind::Off, 60);
                rig.run(12 * FRAMES_PER_BEAT, 64);
                assert_eq!(left_down(&rig), [], "strum {strum}, to {to}, {stands}");
            }
        }
    }
}

#[test]
fn a_held_chord_goes_on_under_a_knob() {
    use moss_project_model::MidiEffect::{Chord, NoteRepeater, Randomizer};
    // The last number does nothing: Lowest Note with As Set, and High Key far above.
    for (effect, sounding, knobs, turned) in [
        (Chord, 3, vec![(4256, 36.)], 4260),
        (Chord, 3, vec![(4256, 480.)], 4260),
        (Randomizer, 1, vec![(4385, 60.)], 4389),
        (Randomizer, 1, vec![(3052, 120.)], 4389),
        (NoteRepeater, 4, vec![(3043, 12.)], 4357),
    ] {
        let plan = |turn: u32| {
            let mut knobs: Vec<_> = knobs.iter().map(|(id, v)| (*id, Some(*v))).collect();
            knobs.push((turned, Some(f64::from(72 + turn))));
            fx_plan(effect, &knobs, &[])
        };
        let mut rig = fx_rig(plan(0));
        rig.send(Message::Play);
        rig.run(1024, 64);
        rig.play_live(HIT, 60);
        rig.run(4 * FRAMES_PER_BEAT, 64);
        assert_eq!(rig.take_log().len(), sounding);
        for turn in 1..=20 {
            rig.set_plan(plan(turn));
            rig.run(640, 64);
        }
        assert_eq!(rig.take_log(), [], "{effect:?} with {knobs:?}");
    }
}

/// Somebody has stopped the song in the first bar and looks for a melody for a while. The clock
/// of the keyboard goes on, but the song has another key only from bar 5 on.
#[test]
fn the_song_key_is_that_of_the_playhead_while_the_song_stands() {
    use moss_project_model::{
        Editor, KeySignature, MidiEffect, Performance, Person, PersonId, TrackKind,
    };
    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let slot = editor
        .insert_midi_effect(track, MidiEffect::Transposer, None)
        .unwrap();
    editor.turn_knobs(slot, &[(4289, Some(1.))]).unwrap();
    for (tick, key) in [(0, "C"), (16 * BEAT, "Db")] {
        editor
            .set_key(tick, KeySignature::parse(key), false)
            .unwrap();
    }
    let chain = editor.project().midi_chain(track).unwrap();
    let mut plan = notes_plan(&[]);
    plan.tracks[0].midi_fx = Some(Arc::new(chain.score(&Performance::default(), None)));
    let mut rig = fx_rig(plan);
    let play = |rig: &mut Rig| {
        for key in [64, 71] {
            rig.play_live(HIT, key);
            rig.run(512, 256);
        }
        attacks(rig).iter().map(|a| a.1).collect::<Vec<_>>()
    };
    for wait in [1, 30] {
        rig.run(wait * FRAMES_PER_BEAT, 256);
        assert_eq!(play(&mut rig), [64, 71]);
        // What was struck in one key ends with its key also after a jump into the other one.
        rig.send(Message::Seek(20 * BEAT));
        rig.run(512, 256);
        for key in [64, 71] {
            rig.play_live(NoteKind::Off, key);
        }
        rig.run(512, 256);
        let releases: Vec<_> = rig.take_log().iter().map(|e| (e.1, e.2)).collect();
        assert_eq!(releases, [(64, false), (71, false)]);
        assert_eq!(play(&mut rig), [63, 70]);
        for key in [64, 71] {
            rig.play_live(NoteKind::Off, key);
        }
        rig.send(Message::Seek(0));
        rig.run(512, 256);
        rig.take_log();
    }
}
