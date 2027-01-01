//! Renders a part of the project as fast as possible, for a file.

use std::collections::TryReserveError;
use std::ops::Range;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use moss_project_model::{LONGEST_TAIL_SECONDS, MAX_TIME, TempoMap, Ticks};
use rtrb::RingBuffer;

use crate::engine::playback_plan::{Compiled, Plan, TrackKey};
use crate::engine::playhead::Playhead;
use crate::engine::realtime::AudioThreadGuard;
use crate::processor::{AudioProcessor, MAX_BLOCK};
use crate::renderer::clips::FRAME_EPSILON;
use crate::renderer::live_input::{LiveQueue, LiveReader};
use crate::renderer::track::{Stereo, Track};
use crate::renderer::{Message, Renderer, Timing};

/// How long a processor may take for a block before it counts as dead.
const PATIENCE: Duration = Duration::from_secs(60);

/// -90 dB. What stays below it is silence.
pub const SILENCE: f32 = 3.162e-5;
/// How long it has to be silent, because an echo may follow.
const SILENCE_SECONDS: f64 = 2.0;
/// The end of a tail that would go on for longer.
const FADE_SECONDS: f64 = 0.5;

/// How the last sounds die away behind a range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tail {
    /// The transport stops with the range, and two seconds of silence end it.
    #[default]
    Stopped,
    /// The transport plays on, as for somebody who listens to the song. Curves go on moving, and
    /// other tracks go on steering effects.
    Playing {
        /// They can let a sound through again after any silence, so only 30 seconds end it.
        may_return: bool,
    },
}

/// What [`render_offline`] has made.
pub struct Rendered {
    /// Interleaved stereo. Not limited, so a loud mix exceeds 1.0.
    pub samples: Vec<f32>,
    /// Extra instrument outputs, captured on the same pass, with identical length.
    pub outputs: Vec<(u8, Vec<f32>)>,
    pub sample_rate: f64,
    /// The frame that belongs to the end of the range. After it, only what was
    /// still sounding then can be heard.
    pub tail_start: usize,
    /// The caller decides where they are dropped, or uses them again.
    pub processors: Vec<Box<dyn AudioProcessor>>,
    /// The caller has stopped it, so `samples` is not complete.
    pub is_cancelled: bool,
}

/// Renders `range` with the code that also plays it, on the calling thread only. The
/// first frame is the start of the range, whatever latency the processors have.
///
/// `processors` are those of the tracks, each with its slot as in
/// [`Engine::set_processor`](crate::Engine::set_processor). They may take as long
/// as they need. They must be new ones, created for `sample_rate`: those of the
/// engine are in use there.
///
/// After the range, what still sounds is rendered until it is below -90 dB, for
/// 30 seconds at most. `progress` is called now and then with the share that is
/// done, and returns whether to go on.
pub fn render_offline(
    plan: &Plan,
    processors: Vec<(TrackKey, usize, Box<dyn AudioProcessor>)>,
    range: Range<Ticks>,
    sample_rate: f64,
    progress: impl FnMut(f32) -> bool,
) -> Rendered {
    let tail = Tail::default();
    render_offline_with(plan, processors, range, tail, 0, sample_rate, progress)
        .expect("offline render buffers")
}

/// The unrounded frame length of the clamped tick range.
pub fn offline_frames(tempo: &TempoMap, range: Range<Ticks>, sample_rate: f64) -> f64 {
    let start = range.start.clamp(0, MAX_TIME);
    let end = range.end.clamp(0, MAX_TIME);
    match tempo.constant() {
        Some(bpm) => (end - start).max(0) as f64 * bpm.samples_per_tick(sample_rate),
        None => {
            (tempo.frames_at(end as f64) - tempo.frames_at(start as f64)) * sample_rate
                / moss_project_model::SAMPLE_RATE
        }
    }
}

/// Like [`render_offline`], with another tail, and with so many threads that help. They play
/// our own devices of several tracks at once, which changes no sample. A single track is never
/// divided. Returns an error if a sample buffer cannot be reserved.
pub fn render_offline_with(
    plan: &Plan,
    processors: Vec<(TrackKey, usize, Box<dyn AudioProcessor>)>,
    range: Range<Ticks>,
    tail: Tail,
    helpers: usize,
    sample_rate: f64,
    mut progress: impl FnMut(f32) -> bool,
) -> Result<Rendered, TryReserveError> {
    let start = range.start.clamp(0, MAX_TIME);
    let length = offline_frames(&plan.tempo, range, sample_rate);
    // The frame that contains the end belongs to what begins there.
    let played = (length + FRAME_EPSILON).floor() as usize;
    let length = length.round() as usize;
    let capacity = length
        .saturating_add(sample_rate as usize)
        .max(MAX_BLOCK)
        .saturating_mul(2);
    let mut samples = Vec::new();
    samples.try_reserve_exact(capacity)?;

    let capture = plan.tracks.iter().find(|t| t.capture_outputs != 0);
    let plan = Compiled::new(plan.clone(), sample_rate);
    let keys: Vec<_> = plan.keys().collect();

    let lead_in = processors.iter().map(|(.., processor)| processor.lead_in());
    let lead_in = lead_in.max().unwrap_or_default();

    let helpers = helpers.min(keys.len().saturating_sub(1));
    // One for each, and three for the transport.
    let messages = keys.len() + processors.len() + 3;
    let (mut to_audio, inbox) = RingBuffer::new(messages);
    let (garbage_in, mut garbage) = RingBuffer::new(messages);
    let tracks = keys.into_iter().map(|key| {
        let track = Track::new(key, sample_rate, Arc::default());
        Message::AddTrack(track)
    });
    let inserts = (processors.into_iter())
        .map(|(track, slot, processor)| Message::Insert(track, slot, Some(processor)));
    let start = [Message::Seek(start)];
    for message in tracks.chain(inserts).chain(start) {
        // There is room for all of them.
        let _ = to_audio.push(message);
    }
    let live = LiveReader::new(Arc::new(LiveQueue::default()));
    let mut job = Job {
        renderer: Renderer::new(sample_rate, plan, inbox, garbage_in, live)
            .without_limiter()
            .with_lead_in()
            .with_helpers(helpers),
        playhead: Playhead::default(),
        samples,
        sample_rate,
        capture: capture.map(|t| t.key),
        outputs: (1..16)
            .filter(|i| capture.is_some_and(|t| t.capture_outputs & (1 << i) != 0))
            .map(|pair| CapturedOutput {
                pair,
                block: [[0.; MAX_BLOCK]; 2],
                samples: Vec::new(),
            })
            .collect(),
        lead_in: 0,
    };
    job.lead_in(lead_in)?;
    let _ = to_audio.push(Message::Play);

    // The first block tells the latency. The sound is that much later.
    let mut is_cancelled = false;
    let mut rendered = 0;
    let tail_frames = (LONGEST_TAIL_SECONDS * sample_rate) as usize;
    let work = played.saturating_add(tail_frames).max(1) as f64;
    while rendered < played && !is_cancelled {
        let frames = (played - rendered).min(MAX_BLOCK);
        job.render(frames)?;
        rendered += frames;
        is_cancelled = !progress((rendered as f64 / work) as f32);
    }
    let latency = job.renderer.latency();
    let mut patience = SILENCE_SECONDS;
    match tail {
        Tail::Stopped => drop(to_audio.push(Message::Tail)),
        Tail::Playing { may_return: false } => {}
        Tail::Playing { may_return: true } => patience = f64::INFINITY,
    }
    if !is_cancelled {
        let before_tail = played as f64 / work;
        let report_tail = |part| progress((before_tail + (1.0 - before_tail) * part) as f32);
        is_cancelled = !job.render_tail(latency + length, patience, report_tail)?;
    }
    job.samples.drain(..(2 * latency).min(job.samples.len()));

    for output in &mut job.outputs {
        let samples = &mut output.samples;
        samples.drain(..(2 * latency).min(samples.len()));
        samples.try_reserve_exact(job.samples.len().saturating_sub(samples.len()))?;
        samples.resize(job.samples.len(), 0.);
    }
    let mut retired = job.renderer.into_processors();
    while let Ok(garbage) = garbage.pop() {
        retired.extend(garbage.into_processors());
    }
    if !is_cancelled {
        is_cancelled = !progress(1.0);
    }
    Ok(Rendered {
        tail_start: length.min(job.samples.len() / 2),
        samples: job.samples,
        outputs: job
            .outputs
            .into_iter()
            .map(|output| (output.pair, output.samples))
            .collect(),
        sample_rate,
        processors: retired,
        is_cancelled,
    })
}

struct CapturedOutput {
    pair: u8,
    block: Stereo,
    samples: Vec<f32>,
}

struct Job {
    renderer: Renderer,
    capture: Option<TrackKey>,
    outputs: Vec<CapturedOutput>,
    /// Nobody looks at it.
    playhead: Playhead,
    samples: Vec<f32>,
    sample_rate: f64,
    /// The frames before the first one in `samples`.
    lead_in: usize,
}

impl Job {
    /// Lets the processors run for so long without any notes.
    fn lead_in(&mut self, time: Duration) -> Result<(), TryReserveError> {
        let began = Instant::now();
        let frames = (time.as_secs_f64() * self.sample_rate).ceil() as usize;
        while self.lead_in < frames {
            self.render(MAX_BLOCK)?;
            self.samples.clear();
            for output in &mut self.outputs {
                output.samples.clear();
            }
            self.lead_in += MAX_BLOCK;
            let played = Duration::from_secs_f64(self.lead_in as f64 / self.sample_rate);
            thread::sleep(played.saturating_sub(began.elapsed()));
        }
        Ok(())
    }

    /// Appends up to [`MAX_BLOCK`] frames, and returns the last one that is not
    /// silent.
    fn render(&mut self, frames: usize) -> Result<Option<usize>, TryReserveError> {
        let start = self.samples.len();
        self.samples.resize(start + 2 * frames, 0.0);
        let frame = self.lead_in + start / 2;
        let now = (frame as f64 / self.sample_rate * 1e9) as u64;
        let timing = Timing {
            now,
            heard_at: now,
            deadline: Instant::now() + PATIENCE,
        };
        let block = &mut self.samples[start..];
        let key = self.capture;
        let outputs = &mut self.outputs;
        {
            let _guard = AudioThreadGuard::enter();
            let capture = |renderer: &mut Renderer, offset, frames| {
                if let Some(track) = key.and_then(|key| renderer.track(key)) {
                    let end = offset + frames;
                    for output in &mut *outputs {
                        let [left, right] = &mut output.block;
                        track.read_pair(
                            output.pair,
                            &mut left[offset..end],
                            &mut right[offset..end],
                        );
                    }
                }
            };
            self.renderer
                .render_with(block, 2, timing, &self.playhead, capture);
        }
        let mut loud = block
            .iter()
            .rposition(|sample| sample.abs() > SILENCE)
            .map(|sample| (start + sample) / 2);
        let latency = self.renderer.latency();
        if let Some(track) = key.and_then(|key| self.renderer.track(key)) {
            // Only the first pair went through the rest of the strip.
            let offset = latency.saturating_sub(track.before_slot(1));
            let padding = if start == 0 { 2 * offset } else { 0 };
            for output in outputs {
                let [left, right] = &output.block;
                let samples = &mut output.samples;
                samples.try_reserve(padding + 2 * frames)?;
                samples.resize(samples.len() + padding, 0.);
                for i in 0..frames {
                    if left[i].abs() > SILENCE || right[i].abs() > SILENCE {
                        loud = loud.max(Some(samples.len() / 2));
                    }
                    samples.extend([left[i], right[i]]);
                }
            }
        }
        Ok(loud)
    }

    /// Renders up to frame `end` in any case, and then until it is silent for `patience`
    /// seconds. Returns `false` if it was stopped.
    fn render_tail(
        &mut self,
        end: usize,
        patience: f64,
        mut progress: impl FnMut(f64) -> bool,
    ) -> Result<bool, TryReserveError> {
        let frames_of = |seconds: f64| (seconds * self.sample_rate) as usize;
        let patience = frames_of(patience);
        let longest = end.saturating_add(frames_of(LONGEST_TAIL_SECONDS));
        let fade = frames_of(FADE_SECONDS);
        let start = self.samples.len() / 2;
        let work = longest.saturating_sub(start).max(1) as f64;
        // The frame after the last loud one.
        let mut audible = end;
        let mut quiet_from = end;
        while self.samples.len() / 2 < longest {
            let frames = (longest - self.samples.len() / 2).min(MAX_BLOCK);
            if self.samples.capacity() - self.samples.len() < 2 * frames {
                // Leave room for the rest of the tail without doubling a long render.
                let remaining = longest.saturating_mul(2) - self.samples.len();
                self.samples.try_reserve_exact(remaining)?;
            }
            if let Some(loud) = self.render(frames)? {
                audible = audible.max(loud + 1);
            }
            // An echo may still have to pass through downstream processors.
            if self.renderer.has_pending_echo() {
                quiet_from = self.samples.len() / 2;
            }
            if self.samples.len() / 2 >= audible.max(quiet_from).saturating_add(patience) {
                self.samples.truncate(2 * audible);
                return Ok(true);
            }
            let done = (self.samples.len() / 2 - start) as f64;
            if !progress(done / work) {
                return Ok(false);
            }
        }
        if audible <= longest - fade {
            self.samples.truncate(2 * audible);
            return Ok(true);
        }
        let start = self.samples.len() - 2 * fade;
        let outputs = self.outputs.iter_mut().map(|output| &mut output.samples);
        for samples in std::iter::once(&mut self.samples).chain(outputs) {
            for (i, frame) in samples[start..]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .enumerate()
            {
                let gain = 1.0 - (i + 1) as f32 / fade as f32;
                frame.iter_mut().for_each(|sample| *sample *= gain);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use moss_project_model::{Bpm, TICKS_PER_QUARTER as BEAT, TempoMap, TimeSignature};

    use super::*;
    use crate::engine::playback_plan::{Fade, PlanClip, PlanNote, PlanTrack};
    use crate::processor::{NoteEvent, Transport};
    use crate::test_synth::TestSynth;

    const RATE: f64 = 48_000.0;

    /// An echo after `delay` frames that comes back with `feedback`, and the
    /// latency of as many frames.
    struct Echo {
        latency: usize,
        feedback: f32,
        line: Vec<f32>,
        at: usize,
    }

    impl Echo {
        fn boxed(latency: usize, delay: usize, feedback: f32) -> Box<dyn AudioProcessor> {
            Box::new(Self {
                latency,
                feedback,
                line: vec![0.0; latency + delay],
                at: 0,
            })
        }
    }

    /// Works for a moment in each block, so that helpers get something to do. If it counts them, it
    /// fails in the tenth one, and only there: nobody may miss that.
    struct Slow(Option<usize>);

    impl AudioProcessor for Slow {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            thread::sleep(Duration::from_micros(100));
            if let Some(blocks) = &mut self.0 {
                *blocks += 1;
                assert!(*blocks != 10, "the device fails, as the test wants");
            }
        }
    }

    /// Eight tracks with a note each and an echo that sounds different on each. `progress` can
    /// stop it.
    fn eight_tracks(
        helpers: usize,
        failing: Option<TrackKey>,
        progress: impl FnMut(f32) -> bool,
    ) -> Result<Rendered, TryReserveError> {
        let tracks = (0..8).map(|n| PlanTrack {
            key: n,
            is_instrument: true,
            notes: PlanNote::sorted([PlanNote {
                start: n as Ticks * BEAT / 8,
                end: 2 * BEAT,
                key: 60 + n as u8,
                velocity: 0.8,
            }]),
            ..PlanTrack::default()
        });
        let plan = Plan {
            tracks: tracks.collect(),
            ..Plan::default()
        };
        let devices = (0..8).flat_map(|n| {
            let failing = (failing == Some(n)).then_some(0);
            let synth: Box<dyn AudioProcessor> = Box::new(TestSynth::new(RATE));
            [
                (n, 0, synth),
                (n, 1, Echo::boxed(0, 900 + 70 * n as usize, 0.5)),
                (n, 2, Box::new(Slow(failing))),
            ]
        });
        let (devices, range, tail) = (devices.collect(), 0..2 * BEAT, Tail::default());
        render_offline_with(&plan, devices, range, tail, helpers, RATE, progress)
    }

    #[test]
    fn a_panic_in_a_piece_fails_the_bounce() {
        let expected = eight_tracks(0, None, go_on).unwrap().samples;
        for helpers in [0, 1, 3] {
            for failing in [0, 7] {
                let bounce = thread::spawn(move || eight_tracks(helpers, Some(failing), go_on));
                assert!(bounce.join().is_err(), "{helpers} helpers, track {failing}");
            }
            assert!(eight_tracks(helpers, None, go_on).unwrap().samples == expected);
        }
    }

    #[test]
    fn two_bounces_at_once_do_not_meet() {
        let expected = eight_tracks(0, None, go_on).unwrap().samples;
        assert!(expected.iter().any(|sample| sample.abs() > 0.01));
        thread::scope(|scope| {
            let bounce = || eight_tracks(3, None, go_on).unwrap().samples;
            let all = [(); 2].map(|()| scope.spawn(bounce));
            for bounced in all {
                assert!(bounced.join().unwrap() == expected);
            }
        });
    }

    #[test]
    fn a_bounce_that_is_cancelled_gives_all_devices_back() {
        let whole = eight_tracks(0, None, go_on).unwrap().samples;
        for helpers in [0, 3] {
            let mut blocks = 0;
            let cancelled = eight_tracks(helpers, None, |_| {
                blocks += 1;
                blocks < 5
            })
            .unwrap();
            assert!(cancelled.is_cancelled);
            assert_eq!(cancelled.processors.len(), 3 * 8);
            let samples = cancelled.samples;
            assert!(!samples.is_empty() && samples.len() < whole.len());
            assert!(samples == whole[..samples.len()]);
        }
    }

    impl AudioProcessor for Echo {
        fn reset(&mut self) {
            self.line.fill(0.0);
        }

        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            right: &mut [f32],
        ) {
            let length = self.line.len();
            for (l, r) in left.iter_mut().zip(right) {
                let direct = match self.latency {
                    0 => *l,
                    latency => self.line[(self.at + length - latency) % length],
                };
                let echo = self.line[self.at] * self.feedback;
                self.line[self.at] = *l + echo;
                self.at = (self.at + 1) % length;
                (*l, *r) = (direct + echo, direct + echo);
            }
        }

        fn latency(&self) -> u32 {
            self.latency as u32
        }
    }

    fn song() -> Plan {
        let mut click = vec![0.0; 2_000];
        (click[0], click[1]) = (1.0, 1.0);
        let samples: Arc<[f32]> = click.into();
        let clips = [BEAT, 2 * BEAT, 4 * BEAT].map(|start| PlanClip {
            reversed: false,
            start,
            end: start + BEAT,
            samples: samples.clone(),
            first_frame: 0,
            gain: 1.0,
            fade_in: Fade::default(),
            fade_out: Fade::default(),
        });
        let tracks = vec![
            PlanTrack {
                key: 1,
                clips: clips.into(),
                ..PlanTrack::default()
            },
            PlanTrack {
                key: 2,
                is_instrument: true,
                notes: PlanNote::sorted([PlanNote {
                    start: 2 * BEAT,
                    end: 9 * BEAT,
                    key: 60,
                    velocity: 1.0,
                }]),
                ..PlanTrack::default()
            },
        ];
        Plan {
            tracks,
            ..Plan::default()
        }
    }

    fn go_on(_: f32) -> bool {
        true
    }

    /// Frames per beat of [`song`].
    fn beat(rate: f64) -> f64 {
        Bpm::default().samples_per_tick(rate) * BEAT as f64
    }

    /// Some plugins wake up with a timer, some time after the first blocks.
    #[test]
    fn a_processor_gets_the_time_to_wake_up() {
        /// Asleep until it has heard something and 50 ms have passed since.
        struct Sleeper {
            since: Option<Instant>,
            synth: TestSynth,
        }
        impl AudioProcessor for Sleeper {
            fn lead_in(&self) -> Duration {
                Duration::from_millis(60)
            }

            fn process(
                &mut self,
                transport: &Transport,
                notes: &[NoteEvent],
                deadline: Instant,
                left: &mut [f32],
                right: &mut [f32],
            ) {
                let since = *self.since.get_or_insert_with(Instant::now);
                if since.elapsed() < Duration::from_millis(50) {
                    // Must not be in the file.
                    left.fill(0.5);
                    return;
                }
                (self.synth).process(transport, notes, deadline, left, right);
            }
        }

        let range = 2 * BEAT..3 * BEAT;
        let render = |processor| {
            let processors = vec![(2, 0, processor)];
            render_offline(&song(), processors, range.clone(), RATE, go_on)
        };
        let synth = || TestSynth::new(RATE);
        let expected = render(Box::new(synth()));
        let rendered = render(Box::new(Sleeper {
            since: None,
            synth: synth(),
        }));
        assert!(expected.samples.iter().any(|sample| *sample != 0.0));
        assert!(rendered.samples == expected.samples);
        assert_eq!(rendered.tail_start, expected.tail_start);
    }

    /// An LFO that keeps time with the song would be heard to jump in an echo.
    #[test]
    fn the_transport_goes_on_behind_the_song() {
        type Heard = (i64, f64, (u8, u8));
        struct Clock(Arc<std::sync::Mutex<Vec<Heard>>>);
        impl AudioProcessor for Clock {
            fn process(
                &mut self,
                transport: &Transport,
                _: &[NoteEvent],
                _: Instant,
                left: &mut [f32],
                _: &mut [f32],
            ) {
                let Transport {
                    position_samples,
                    bpm,
                    time_signature,
                    ..
                } = *transport;
                let heard = (position_samples, bpm, time_signature);
                self.0.lock().unwrap().push(heard);
                left.fill(1.0);
            }
        }
        let mut song = song();
        song.tracks.remove(0);
        // Both are told in their frame, also there.
        let mut changing = song.clone();
        changing.bars.set(4 * BEAT, TimeSignature::new(3, 4));
        let faster = Bpm::new(150.).unwrap();
        changing.tempo = TempoMap::new(Bpm::default(), [(5 * BEAT + 1234, faster, None)]);
        for (song, start) in [(&song, 0), (&song, 2 * BEAT), (&changing, 2 * BEAT)] {
            let render = |tail| {
                let heard = Arc::default();
                let clock: Box<dyn AudioProcessor> = Box::new(Clock(Arc::clone(&heard)));
                let range = start..start + BEAT;
                render_offline_with(song, vec![(2, 0, clock)], range, tail, 0, RATE, go_on)
                    .unwrap();
                Arc::into_inner(heard).unwrap().into_inner().unwrap()
            };
            let played = render(Tail::Playing { may_return: false });
            assert!(played.len() > 1000);
            assert_eq!(render(Tail::Stopped), played);
        }
    }

    /// Repro-1 has a thump in the first note that comes soon after the transport has
    /// started, so a region would sound different at the start of a file.
    #[test]
    fn the_transport_moves_before_the_first_note() {
        struct Cold {
            warm: usize,
            heard: Arc<std::sync::Mutex<Vec<Transport>>>,
        }
        impl AudioProcessor for Cold {
            fn lead_in(&self) -> Duration {
                Duration::from_millis(50)
            }

            fn process(
                &mut self,
                transport: &Transport,
                notes: &[NoteEvent],
                _: Instant,
                left: &mut [f32],
                _: &mut [f32],
            ) {
                self.heard.lock().unwrap().push(*transport);
                if !notes.is_empty() && self.warm < 2_000 {
                    left.fill(1.0);
                }
                self.warm += if transport.playing { left.len() } else { 0 };
            }
        }

        for start in [0, 2 * BEAT] {
            let heard = Arc::default();
            let cold = Cold {
                warm: 0,
                heard: Arc::clone(&heard),
            };
            let mut song = song();
            song.tracks.remove(0);
            song.tracks[0].notes = PlanNote::sorted([PlanNote {
                start,
                end: start + BEAT,
                key: 60,
                velocity: 1.0,
            }]);
            let range = start..start + BEAT;
            let processors: Vec<(_, _, Box<dyn AudioProcessor>)> = vec![(2, 0, Box::new(cold))];
            let rendered = render_offline(&song, processors, range, RATE, go_on);
            assert!(rendered.samples.iter().all(|sample| *sample == 0.0));
            let heard = heard.lock().unwrap();
            assert!(heard.iter().take(5).all(|transport| transport.playing));
            // It moves on from the start, and then comes back.
            let first = (start as f64 / BEAT as f64 * beat(RATE)) as i64;
            let at: Vec<_> = heard.iter().map(|t| t.position_samples - first).collect();
            assert_eq!(at[..5], [0, 512, 1024, 1536, 2048]);
            assert_eq!(at[5..7], [0, 512]);
        }
    }

    #[test]
    fn the_file_starts_with_the_range_whatever_the_latency() {
        for rate in [44_100.0, 48_000.0] {
            for latency in [0, 777] {
                let processors = vec![(1, 1, Echo::boxed(latency, 1, 0.0))];
                let range = 2 * BEAT..4 * BEAT;
                let rendered = render_offline(&song(), processors, range, rate, go_on);
                let length = (2.0 * beat(rate)).round() as usize;
                // The click on the first frame is there, and the one at the end
                // of the range is not.
                assert_eq!(rendered.samples[..2], [1.0, 1.0]);
                assert!(rendered.samples[2..].iter().all(|sample| *sample == 0.0));
                assert_eq!(rendered.samples.len(), 2 * length);
                assert_eq!(rendered.tail_start, length);
                assert_eq!(rendered.processors.len(), 1);
                assert!(!rendered.is_cancelled);
            }
        }
    }

    /// At 140 BPM, a bar ends between two frames. What begins there is the next bar.
    #[test]
    fn a_note_on_the_end_of_a_range_is_not_in_the_file() {
        let bar = 4 * BEAT;
        for (bpm, bars) in [(120., 1), (140., 1), (140., 4), (97., 1), (97., 2)] {
            let mut plan = song();
            plan.tempo = moss_project_model::Bpm::new(bpm).unwrap().into();
            plan.tracks.remove(0);
            let end = bars * bar;
            plan.tracks[0].notes = PlanNote::sorted([PlanNote {
                start: end,
                end: end + BEAT,
                key: 60,
                velocity: 1.0,
            }]);
            for tail in [Tail::Stopped, Tail::Playing { may_return: false }] {
                let synth: Box<dyn AudioProcessor> = Box::new(TestSynth::new(RATE));
                let rendered =
                    render_offline_with(&plan, vec![(2, 0, synth)], 0..end, tail, 0, RATE, go_on)
                        .unwrap();
                let length = (bars as f64 * 4. * 60. / bpm * RATE).round() as usize;
                assert_eq!(rendered.tail_start, length, "{bpm} BPM, {bars} bars");
                let is_silent = rendered.samples.iter().all(|sample| *sample == 0.);
                assert_eq!(is_silent, tail == Tail::Stopped, "{bpm} BPM, {bars} bars");
            }
        }
    }

    #[test]
    fn an_echo_on_a_bus_rings_out_without_limiting_or_resetting() {
        let mut plan = song();
        plan.tracks[0].output = Some(3);
        plan.tracks.push(PlanTrack {
            key: 3,
            gain: 2.0,
            ..PlanTrack::default()
        });
        let processors = vec![(3, 1, Echo::boxed(37, 30_000, 0.5))];
        let rendered = render_offline(&plan, processors, 2 * BEAT..3 * BEAT, RATE, go_on);
        assert_eq!(rendered.samples[..2], [2.0; 2]);
        assert!(rendered.tail_start < 30_000);
        assert_eq!(rendered.samples[60_000..60_002], [1.0; 2]);
        assert_eq!(rendered.samples[2 * 60_037], 0.5);
    }

    #[test]
    fn the_tail_lasts_until_it_is_silent() {
        // Half as loud every second.
        let processors = vec![(1, 1, Echo::boxed(100, 48_000, 0.5))];
        let rendered = render_offline(&song(), processors, 2 * BEAT..3 * BEAT, RATE, go_on);
        assert_eq!(rendered.tail_start, beat(RATE) as usize);
        // The last echo above -90 dB is the 14th: 2^-14 is -84 dB.
        assert_eq!(rendered.samples.len() / 2, 14 * 48_100 + 1);

        // One that never ends is faded out.
        let processors = vec![(1, 1, Echo::boxed(0, 1_000, 1.0))];
        let rendered = render_offline(&song(), processors, 2 * BEAT..3 * BEAT, RATE, go_on);
        let frames = rendered.samples.len() / 2;
        assert_eq!(frames, rendered.tail_start + 30 * 48_000);
        assert_eq!(rendered.samples[2 * 48_000], 1.0);
        assert!(
            rendered.samples[2 * frames - 2_000..]
                .iter()
                .all(|s| s.abs() < 0.05)
        );
    }

    #[test]
    fn it_sounds_like_the_live_engine_and_the_same_each_time() {
        let render = || {
            let processors: Vec<(_, _, Box<dyn AudioProcessor>)> = vec![
                (2, 0, Box::new(TestSynth::new(RATE))),
                (2, 1, Echo::boxed(0, 1_000, 0.3)),
            ];
            render_offline(&song(), processors, 0..4 * BEAT, RATE, go_on)
        };
        let rendered = render();
        assert!(rendered.samples == render().samples);

        let mut engine = crate::Engine::offline(song(), RATE);
        engine.set_processor(2, 0, Some(Box::new(TestSynth::new(RATE))));
        engine.set_processor(2, 1, Some(Echo::boxed(0, 1_000, 0.3)));
        // Effects fade in when they are inserted.
        engine.advance(Duration::from_millis(100));
        engine.play();
        let live = engine.advance(Duration::from_secs_f64(4.0 * beat(RATE) / RATE));
        let end = 2 * rendered.tail_start;
        let same = (rendered.samples[..end].iter().zip(&live)).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(same);
    }

    /// The echo of the last note goes through a gate that another track opens, once more after
    /// three seconds.
    #[test]
    fn a_tail_can_go_on_with_the_song() {
        struct Gate([f32; MAX_BLOCK]);
        impl AudioProcessor for Gate {
            fn side_chain(&mut self, left: &[f32], _: &[f32]) {
                self.0[..left.len()].copy_from_slice(left);
            }
            fn process(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                left: &mut [f32],
                right: &mut [f32],
            ) {
                for ((left, right), key) in left.iter_mut().zip(right).zip(&self.0) {
                    let gain = f32::from(key.abs() > 0.01);
                    (*left, *right) = (*left * gain, *right * gain);
                }
            }
        }
        let track = |key, notes: &[Ticks]| PlanTrack {
            key,
            is_instrument: true,
            notes: PlanNote::sorted(notes.iter().map(|&start| PlanNote {
                start,
                end: start + BEAT,
                key: 60,
                velocity: 1.0,
            })),
            ..Default::default()
        };
        let mut plan = Plan {
            tracks: vec![track(1, &[0]), track(2, &[0, 2 * BEAT, 8 * BEAT])],
            ..song()
        };
        plan.tracks[0].side_chains[2] = Some(2);
        plan.tracks[1].output_is_off = true;
        let processors = || -> Vec<(_, _, Box<dyn AudioProcessor>)> {
            vec![
                (1, 0, Box::new(TestSynth::new(RATE))),
                (1, 1, Echo::boxed(0, 12_000, 0.95)),
                (1, 2, Box::new(Gate([0.0; MAX_BLOCK]))),
                (2, 0, Box::new(TestSynth::new(RATE))),
            ]
        };
        let mut engine = crate::Engine::offline(plan.clone(), RATE);
        for (track, slot, processor) in processors() {
            engine.set_processor(track, slot, Some(processor));
        }
        engine.advance(Duration::from_millis(100));
        engine.play();
        let live = engine.advance(Duration::from_secs_f64(10.0 * beat(RATE) / RATE));
        let render = |tail| {
            let rendered =
                render_offline_with(&plan, processors(), 0..BEAT, tail, 0, RATE, go_on).unwrap();
            assert_eq!(rendered.tail_start, beat(RATE) as usize);
            rendered.samples
        };
        let last_note = 2 * 8 * beat(RATE) as usize;
        let whole = render(Tail::Playing { may_return: true });
        assert!(whole.len() > last_note + 1_000);
        let same = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(same(&whole, &live));
        // Without that, the first silence of two seconds ends it.
        let short = render(Tail::Playing { may_return: false });
        assert!(short.len() < last_note && same(&short, &live));
        // Nothing opens the gate any more.
        let stopped = render(Tail::Stopped);
        assert!(stopped.len() < 2 * 2 * beat(RATE) as usize);
    }

    #[test]
    fn the_first_sample_has_its_full_level_also_above_full_scale() {
        let mut plan = song();
        plan.tracks[0].gain = 2.0;
        struct Louder;
        impl AudioProcessor for Louder {
            fn process(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                left: &mut [f32],
                _: &mut [f32],
            ) {
                left.iter_mut().for_each(|sample| *sample *= 1.5);
            }
        }
        let processors: Vec<(_, _, Box<dyn AudioProcessor>)> = vec![(1, 1, Box::new(Louder))];
        let rendered = render_offline(&plan, processors, 2 * BEAT..3 * BEAT, RATE, go_on);
        assert_eq!(rendered.samples[..2], [3.0, 2.0]);
    }

    #[test]
    fn a_processor_that_takes_its_time_is_waited_for() {
        /// Is asked three times before it is done.
        struct Slow(u32);
        impl AudioProcessor for Slow {
            fn process(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                _: &mut [f32],
                _: &mut [f32],
            ) {
                unreachable!();
            }
            fn begin(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                _: &[f32],
                _: &[f32],
            ) -> bool {
                self.0 = 0;
                true
            }
            fn finish(&mut self, _: Instant, left: &mut [f32], _: &mut [f32]) -> bool {
                self.0 += 1;
                left.fill(0.5);
                self.0 > 3
            }
        }
        let processors: Vec<(_, _, Box<dyn AudioProcessor>)> = vec![(2, 0, Box::new(Slow(0)))];
        let rendered = render_offline(&song(), processors, 0..BEAT, RATE, go_on);
        let length = 2 * beat(RATE) as usize;
        let left = rendered.samples[..length].iter().step_by(2);
        assert!(left.eq(&vec![0.5; length / 2]));
    }

    #[test]
    fn a_render_whose_buffer_cannot_be_reserved_returns_an_error() {
        let result =
            render_offline_with(&song(), vec![], 0..BEAT, Tail::Stopped, 0, f64::MAX, go_on);
        assert!(result.is_err());
    }

    #[test]
    fn render_progress_keeps_moving_in_the_tail() {
        let mut progress = Vec::new();
        let rendered = render_offline(&song(), vec![], 0..BEAT, RATE, |done| {
            progress.push(done);
            true
        });
        let body = rendered.tail_start.div_ceil(MAX_BLOCK);
        assert!(progress.is_sorted());
        assert!(progress[body] > progress[body - 1]);
        assert!(progress[body + 1] > progress[body]);
        assert!(progress[body + 1] < 1.0);
        assert_eq!(progress.last(), Some(&1.0));
    }

    #[test]
    fn it_can_be_cancelled_and_returns_every_processor() {
        let mut calls = 0;
        let mut last = 0.0;
        let processors: Vec<(_, _, Box<dyn AudioProcessor>)> = vec![
            (2, 0, Box::new(TestSynth::new(RATE))),
            (9, 0, Box::new(TestSynth::new(RATE))),
            (2, 99, Box::new(TestSynth::new(RATE))),
        ];
        let rendered = render_offline(&song(), processors, 0..8 * BEAT, RATE, |done| {
            calls += 1;
            assert!(done > last);
            last = done;
            calls < 5
        });
        assert!(rendered.is_cancelled);
        assert_eq!((calls, rendered.processors.len()), (5, 3));
        let empty = render_offline(&song(), vec![], BEAT..BEAT, RATE, go_on);
        assert!(empty.samples.is_empty());
    }
}
