//! Everything that runs inside the audio callback.
//!
//! # Real-time rules
//!
//! Code in this module must finish before the sound card needs the buffer,
//! typically within a few milliseconds. Anything with unbounded latency is
//! therefore forbidden:
//!
//! * **No allocation and no freeing.** Buffers are allocated in
//!   [`Renderer::new`]. Replaced objects are sent back through the garbage
//!   ring and freed on the main thread.
//! * **No locks.** Messages arrive through a wait-free ring buffer and status
//!   leaves through atomics.
//! * **No logging, and no syscalls**, with one exception: a plugin in a process of
//!   its own is woken up and waited for, but never beyond the callback's
//!   deadline. See [`AudioProcessor::process`].
//! * **No panics.** Indexing is bounded by the constants below.
//!
//! The renderer knows nothing about the sound card, so tests drive it offline.

use std::f64::consts::TAU;
use std::time::Instant;

use moss_model::{TICKS_PER_QUARTER, Ticks};
use rtrb::{Consumer, Producer};

use crate::metronome::Metronome;
use crate::processor::{AudioProcessor, MAX_BLOCK, MAX_EVENTS, NoteEvent, NoteKind, Transport};
use crate::schedule::{Schedule, ScheduledNote};

/// New notes accepted per block. Leaves room in [`MAX_EVENTS`] for a note-off
/// for each held key plus one for each new note, so a note-off is never lost.
const MAX_NOTE_ONS: usize = 128;
const _: () = assert!(MAX_NOTE_ONS + 128 + MAX_NOTE_ONS <= MAX_EVENTS);

const TONE_GAIN: f32 = 0.04;
/// Fade at the edges of each tone and on play/stop, to avoid clicks.
const FADE_SECONDS: f64 = 0.005;

/// Tolerance for comparing times, in frames. Block positions are sums of
/// rounded numbers; without this, a note that is due exactly on a block
/// boundary could land one frame early.
const FRAME_EPSILON: f64 = 1e-3;

/// Where a plugin sits in the instrument track's chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    /// Turns notes into audio.
    Instrument,
    /// Processes the instrument's output.
    Effect,
}

pub(crate) enum Message {
    Schedule(Box<Schedule>),
    Insert(Slot, Option<Box<dyn AudioProcessor>>),
    Play,
    Stop,
    Seek(Ticks),
    Loop(Option<(Ticks, Ticks)>),
    Metronome(bool),
}

/// Objects the audio thread is done with, on their way to being freed.
pub(crate) enum Garbage {
    Schedule(#[expect(dead_code, reason = "only dropped")] Box<Schedule>),
    Processor(Box<dyn AudioProcessor>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Stopped,
    Playing,
    /// Fading out. When silent, playback returns to where it was stopped:
    /// `position` and `notes_from` get these values back.
    Stopping {
        position: f64,
        notes_from: f64,
    },
}

pub(crate) struct Renderer {
    sample_rate: f64,
    inbox: Consumer<Message>,
    garbage: Producer<Garbage>,

    schedule: Box<Schedule>,
    instrument: Option<Box<dyn AudioProcessor>>,
    effect: Option<Box<dyn AudioProcessor>>,

    state: State,
    /// Project time of the next frame, in ticks. Fractional, because frames
    /// do not fall on ticks.
    ///
    /// Everything that is due during a frame happens on that frame. So the frame
    /// in which a loop ends is the first one of the next lap, and its position
    /// can be a fraction of a frame before the loop start.
    position: f64,
    /// Notes starting at or after this tick have not been played yet. Normally
    /// within [`FRAME_EPSILON`] of `position`; just after a loop wraps it is
    /// exactly the loop start.
    notes_from: f64,
    /// Seeks received so far.
    seeks: u64,
    looping: Option<(Ticks, Ticks)>,
    continuous_samples: i64,

    /// End tick of each sounding key.
    held: [Option<Ticks>; 128],
    release_all: bool,
    events: EventList,

    tone_level: f32,
    metronome: Metronome,
    metronome_on: bool,

    left: Box<[f32; MAX_BLOCK]>,
    right: Box<[f32; MAX_BLOCK]>,
}

impl Renderer {
    pub fn new(
        sample_rate: f64,
        schedule: Box<Schedule>,
        inbox: Consumer<Message>,
        garbage: Producer<Garbage>,
    ) -> Self {
        Self {
            sample_rate,
            inbox,
            garbage,
            schedule,
            instrument: None,
            effect: None,
            state: State::Stopped,
            position: 0.0,
            notes_from: 0.0,
            seeks: 0,
            looping: None,
            continuous_samples: 0,
            held: [None; 128],
            release_all: false,
            events: EventList::default(),
            tone_level: 0.0,
            metronome: Metronome::new(sample_rate),
            metronome_on: false,
            left: Box::new([0.0; MAX_BLOCK]),
            right: Box::new([0.0; MAX_BLOCK]),
        }
    }

    fn ticks_per_frame(&self) -> f64 {
        self.schedule.bpm.samples_per_tick(self.sample_rate).recip()
    }

    /// Fills `output`, interleaved, with `channels` samples per frame. Returns
    /// the peak level of the left and right channels.
    ///
    /// Calls `on_block(frame, ticks, ticks_per_second, seeks)` for each stretch
    /// of continuous playback: from `frame` on, the position is `ticks`, and
    /// `seeks` seeks have been carried out.
    ///
    /// Nothing waits for a plugin beyond `deadline`.
    pub fn render(
        &mut self,
        output: &mut [f32],
        channels: usize,
        deadline: Instant,
        mut on_block: impl FnMut(usize, f64, f64, u64),
    ) -> [f32; 2] {
        self.receive();
        let frames = output.len() / channels.max(1);
        for processor in [&mut self.instrument, &mut self.effect]
            .into_iter()
            .flatten()
        {
            processor.begin_callback(frames);
        }
        let mut peaks = [0.0f32; 2];
        let mut rendered = 0;
        let mut rest = output;
        while rest.len() >= channels && channels > 0 {
            let (position, ticks_per_second) = match self.state {
                State::Playing => (self.position, self.sample_rate * self.ticks_per_frame()),
                // What is heard while fading out is taken back afterwards.
                State::Stopping { position, .. } => (position, 0.0),
                State::Stopped => (self.position, 0.0),
            };
            on_block(rendered, position, ticks_per_second, self.seeks);
            let frames = self.render_block((rest.len() / channels).min(MAX_BLOCK), deadline);
            let (block, tail) = rest.split_at_mut(frames * channels);
            rest = tail;
            rendered += frames;
            for (i, frame) in block.chunks_exact_mut(channels).enumerate() {
                let (l, r) = (self.left[i], self.right[i]);
                peaks = [peaks[0].max(l.abs()), peaks[1].max(r.abs())];
                match frame {
                    [mono] => *mono = (l + r) * 0.5,
                    [first, second, others @ ..] => {
                        *first = l;
                        *second = r;
                        others.fill(0.0);
                    }
                    [] => {}
                }
            }
        }
        rest.fill(0.0);
        peaks
    }

    fn receive(&mut self) {
        // A message can retire one object. If there is no room to send it back,
        // leave the message queued for the next callback.
        while self.garbage.slots() > 0 {
            let Ok(message) = self.inbox.pop() else {
                return;
            };
            match message {
                Message::Schedule(new) => {
                    let old = std::mem::replace(&mut self.schedule, new);
                    self.retire(Garbage::Schedule(old));
                }
                Message::Insert(slot, new) => {
                    let current = match slot {
                        Slot::Instrument => &mut self.instrument,
                        Slot::Effect => &mut self.effect,
                    };
                    let old = std::mem::replace(current, new);
                    if slot == Slot::Instrument {
                        // The new instrument never saw these note-ons.
                        self.held = [None; 128];
                    }
                    if let Some(old) = old {
                        self.retire(Garbage::Processor(old));
                    }
                }
                Message::Play => {
                    self.return_to_stop();
                    self.state = State::Playing;
                }
                Message::Stop => {
                    if self.state == State::Playing {
                        self.state = State::Stopping {
                            position: self.position,
                            notes_from: self.notes_from,
                        };
                        self.release_all = true;
                    }
                }
                Message::Seek(tick) => {
                    self.seeks += 1;
                    self.position = tick.max(0) as f64;
                    self.notes_from = self.position;
                    self.release_all = true;
                    if let State::Stopping { .. } = self.state {
                        self.state = State::Stopping {
                            position: self.position,
                            notes_from: self.notes_from,
                        };
                    }
                }
                Message::Loop(range) => self.looping = range.filter(|(start, end)| start < end),
                Message::Metronome(on) => self.metronome_on = on,
            }
        }
    }

    fn retire(&mut self, object: Garbage) {
        if let Err(rtrb::PushError::Full(object)) = self.garbage.push(object) {
            // Unreachable: `receive` checks for space. Leaking is the only
            // real-time-safe way out if that ever changes.
            std::mem::forget(object);
        }
    }

    /// If fading out, takes back the distance covered since the stop.
    fn return_to_stop(&mut self) {
        if let State::Stopping {
            position,
            notes_from,
        } = self.state
        {
            self.position = position;
            self.notes_from = notes_from;
        }
    }

    /// Renders up to `max_frames` into `left` and `right`, stopping early at
    /// the loop end. Returns the number of frames, at least one.
    fn render_block(&mut self, max_frames: usize, deadline: Instant) -> usize {
        let per_frame = self.ticks_per_frame();
        let advancing = self.state != State::Stopped;
        // Only a playhead that is before the loop end wraps. One placed after
        // it plays on.
        let wrap = match (self.state, self.looping) {
            (State::Playing, Some((start, end))) if self.position < end as f64 => {
                Some((start as f64, end as f64))
            }
            _ => None,
        };
        let frames = match wrap {
            Some((_, end)) => {
                let until_end = (end - self.position) / per_frame + FRAME_EPSILON;
                (until_end as usize).clamp(1, max_frames)
            }
            None => max_frames,
        };
        let next = self.position + frames as f64 * per_frame;
        // The loop ends within the frame after this block.
        let wrap = wrap.filter(|(_, end)| *end < next + per_frame * (1.0 - FRAME_EPSILON));
        let until = match wrap {
            Some((_, end)) => end,
            None => next - FRAME_EPSILON * per_frame,
        };

        self.events.clear();
        self.collect_note_offs_for_release();
        if self.state == State::Playing {
            self.collect_notes(until, per_frame, frames);
        }
        self.events.sort();

        // The bar that begins within the first frame counts already, as it does
        // for notes and clicks. After a loop, the position can be that early.
        let first = self.position + per_frame * (1.0 - FRAME_EPSILON);
        let bar = self.schedule.bars.at(first as Ticks);
        let position = self.position.max(bar.start as f64);
        let transport = Transport {
            playing: self.state == State::Playing,
            bpm: self.schedule.bpm.get(),
            position_beats: position / TICKS_PER_QUARTER as f64,
            time_signature: (bar.signature.beats(), bar.signature.unit()),
            bar_start_beats: bar.start as f64 / TICKS_PER_QUARTER as f64,
            position_samples: (position / per_frame).round() as i64,
            continuous_samples: self.continuous_samples,
            loop_beats: self.looping.map(|(start, end)| {
                (
                    start as f64 / TICKS_PER_QUARTER as f64,
                    end as f64 / TICKS_PER_QUARTER as f64,
                )
            }),
        };
        let left = &mut self.left[..frames];
        let right = &mut self.right[..frames];
        left.fill(0.0);
        right.fill(0.0);
        let notes = self.events.as_slice();
        if let Some(instrument) = &mut self.instrument {
            instrument.process(&transport, notes, deadline, left, right);
            // Even a finite sample can overflow in a feedback loop. Leave 120 dB
            // of headroom for effects that expect a hot input.
            for sample in left.iter_mut().chain(right.iter_mut()) {
                if !sample.is_finite() || sample.abs() > 1_000_000.0 {
                    *sample = 0.0;
                }
            }
        }
        if let Some(effect) = &mut self.effect {
            effect.process(&transport, &[], deadline, left, right);
        }
        self.add_tones(frames, per_frame);
        self.add_metronome(until, per_frame, frames);
        self.limit(frames);

        self.continuous_samples += frames as i64;
        if advancing {
            self.position = next;
            self.notes_from = until;
            if let Some((start, end)) = wrap {
                self.position = start + (next - end);
                self.notes_from = start;
                self.release_all = true;
            }
        }
        if matches!(self.state, State::Stopping { .. }) && self.tone_level <= 0.0 {
            self.return_to_stop();
            self.state = State::Stopped;
        }
        frames
    }

    fn collect_note_offs_for_release(&mut self) {
        if !std::mem::take(&mut self.release_all) {
            return;
        }
        for (key, held) in self.held.iter_mut().enumerate() {
            if held.take().is_some() {
                self.events.push(0, key as u8, NoteKind::Off);
            }
        }
    }

    /// Queues the note-ons in `notes_from..until` and the note-offs due before
    /// `until`.
    fn collect_notes(&mut self, until: f64, per_frame: f64, frames: usize) {
        let position = self.position;
        let offset_of = |tick| frame_of(tick, position, per_frame, frames) as u32;

        let notes = &self.schedule.notes;
        let first = notes.partition_point(|n| (n.start as f64) < self.notes_from);
        for note in notes[first..]
            .iter()
            .take_while(|n| (n.start as f64) < until)
            .take(MAX_NOTE_ONS)
        {
            let ScheduledNote {
                start,
                end,
                key,
                velocity,
            } = *note;
            let held = &mut self.held[usize::from(key & 127)];
            // The key may still be down from an overlapping note.
            if let Some(previous_end) = held.replace(end) {
                let off = offset_of(previous_end.min(start));
                self.events.push(off, key, NoteKind::Off);
            }
            self.events
                .push(offset_of(start), key, NoteKind::On { velocity });
        }

        for (key, held) in self.held.iter_mut().enumerate() {
            if let Some(end) = *held
                && (end as f64) < until
            {
                self.events.push(offset_of(end), key as u8, NoteKind::Off);
                *held = None;
            }
        }
    }

    fn add_tones(&mut self, frames: usize, per_frame: f64) {
        let target = f32::from(u8::from(self.state == State::Playing));
        if self.tone_level == 0.0 && target == 0.0 {
            return;
        }
        let fade_ticks = FADE_SECONDS * self.sample_rate * per_frame;
        let seconds_per_tick = 1.0 / (self.sample_rate * per_frame);
        let block_start = self.position;
        let block_end = block_start + frames as f64 * per_frame;
        let level_start = self.tone_level;
        let level_step = (1.0 / (FADE_SECONDS * self.sample_rate)) as f32 * (target * 2.0 - 1.0);
        let level_at = |i: usize| (level_start + level_step * (i + 1) as f32).clamp(0.0, 1.0);

        for (t, track) in self.schedule.tones.iter().enumerate() {
            // Spread the tracks slightly across the stereo field.
            let pan = (t as f32 / self.schedule.tones.len().max(2) as f32 - 0.5) * 0.6;
            let (gain_l, gain_r) = (TONE_GAIN * (1.0 - pan), TONE_GAIN * (1.0 + pan));
            // A scan is fine here: clip starts are sorted but ends are not, and
            // a track has at most a few hundred clips.
            for &(start, end) in &track.clips {
                let (start, end) = (start as f64, end as f64);
                if start >= block_end {
                    break;
                }
                if end <= block_start {
                    continue;
                }
                for i in 0..frames {
                    let tick = block_start + i as f64 * per_frame;
                    if tick < start || tick >= end {
                        continue;
                    }
                    let edge = ((tick - start).min(end - tick) / fade_ticks).min(1.0) as f32;
                    let cycles = (tick - start) * seconds_per_tick * track.hz;
                    let sample = (cycles.fract() * TAU).sin() as f32 * edge * level_at(i);
                    self.left[i] += sample * gain_l;
                    self.right[i] += sample * gain_r;
                }
            }
        }
        self.tone_level = level_at(frames - 1);
    }

    /// Clicks on every beat in `notes_from..until`.
    fn add_metronome(&mut self, until: f64, per_frame: f64, frames: usize) {
        let mut done = 0;
        if self.metronome_on && self.state == State::Playing {
            let mut beat = self.schedule.bars.next_beat(self.notes_from);
            while (beat.start as f64) < until {
                let frame = frame_of(beat.start, self.position, per_frame, frames);
                (self.metronome).add_to(&mut self.left[done..frame], &mut self.right[done..frame]);
                self.metronome.strike(beat.opens_bar);
                done = frame;
                beat = self.schedule.bars.next_beat((beat.start + 1) as f64);
            }
        }
        (self.metronome).add_to(&mut self.left[done..frames], &mut self.right[done..frames]);
    }

    /// Protects the speakers from a plugin that produces NaN or runaway levels.
    fn limit(&mut self, frames: usize) {
        for sample in self.left[..frames]
            .iter_mut()
            .chain(&mut self.right[..frames])
        {
            *sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
    }
}

/// The frame during which `tick` is due, in a block of `frames` frames that
/// starts at `position`.
fn frame_of(tick: Ticks, position: f64, per_frame: f64, frames: usize) -> usize {
    let frame = (tick as f64 - position) / per_frame + FRAME_EPSILON;
    (frame.max(0.0) as usize).min(frames - 1)
}

/// A fixed-capacity event buffer.
struct EventList {
    events: [NoteEvent; MAX_EVENTS],
    len: usize,
}

impl Default for EventList {
    fn default() -> Self {
        let unused = NoteEvent {
            offset: 0,
            key: 0,
            kind: NoteKind::Off,
        };
        Self {
            events: [unused; MAX_EVENTS],
            len: 0,
        }
    }
}

impl EventList {
    fn clear(&mut self) {
        self.len = 0;
    }

    fn push(&mut self, offset: u32, key: u8, kind: NoteKind) {
        if let Some(slot) = self.events.get_mut(self.len) {
            *slot = NoteEvent { offset, key, kind };
            self.len += 1;
        }
    }

    /// Orders by time. At the same frame, note-offs come first, so a repeated
    /// key is released before it is struck again.
    fn sort(&mut self) {
        self.events[..self.len]
            .sort_unstable_by_key(|e| (e.offset, matches!(e.kind, NoteKind::On { .. })));
    }

    fn as_slice(&self) -> &[NoteEvent] {
        &self.events[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use moss_model::{Bars, Bpm, TimeSignature};
    use rtrb::RingBuffer;

    use super::*;
    use crate::schedule::ToneTrack;
    use crate::test_synth::TestSynth;

    const RATE: f64 = 48_000.0;
    const BEAT: Ticks = TICKS_PER_QUARTER;
    /// A bar of 7/8.
    const BAR: Ticks = 7 * BEAT / 2;
    /// At 125 bpm, so every second tick is a whole number of frames.
    const FRAMES_PER_BEAT: usize = 23_040;

    /// Records the absolute frame of every event it receives.
    struct Recorder {
        log: Arc<Mutex<Vec<(i64, u8, bool)>>>,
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
                log.push((frame, n.key, matches!(n.kind, NoteKind::On { .. })));
            }
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            *self.drops.lock().unwrap() += 1;
        }
    }

    struct Rig {
        renderer: Renderer,
        to_audio: Producer<Message>,
        garbage: Consumer<Garbage>,
        log: Arc<Mutex<Vec<(i64, u8, bool)>>>,
        drops: Arc<Mutex<usize>>,
    }

    impl Rig {
        fn new(notes: &[(Ticks, Ticks, u8)]) -> Self {
            let (to_audio, inbox) = RingBuffer::new(16);
            let (garbage_tx, garbage) = RingBuffer::new(1);
            let mut rig = Self {
                renderer: Renderer::new(RATE, schedule(notes), inbox, garbage_tx),
                to_audio,
                garbage,
                log: Arc::default(),
                drops: Arc::default(),
            };
            rig.send(Message::Insert(Slot::Instrument, Some(rig.recorder())));
            rig
        }

        fn recorder(&self) -> Box<dyn AudioProcessor> {
            Box::new(Recorder {
                log: self.log.clone(),
                drops: self.drops.clone(),
            })
        }

        fn send(&mut self, message: Message) {
            self.to_audio.push(message).ok().unwrap();
        }

        /// Renders `frames` through callbacks of `callback` frames each.
        fn run(&mut self, frames: usize, callback: usize) -> Vec<f32> {
            let mut out = vec![0.0; frames * 2];
            for chunk in out.chunks_mut(callback * 2) {
                self.renderer
                    .render(chunk, 2, Instant::now(), |_, _, _, _| {});
            }
            out
        }

        fn take_log(&self) -> Vec<(i64, u8, bool)> {
            std::mem::take(&mut *self.log.lock().unwrap())
        }
    }

    fn schedule(notes: &[(Ticks, Ticks, u8)]) -> Box<Schedule> {
        Box::new(Schedule {
            bpm: Bpm::new(125.0).unwrap(),
            bars: Bars::default(),
            notes: notes
                .iter()
                .map(|&(start, end, key)| ScheduledNote {
                    start,
                    end,
                    key,
                    velocity: 1.0,
                })
                .collect(),
            tones: Vec::new(),
        })
    }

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

        let mut rig = Rig::new(&[]);
        rig.send(Message::Insert(Slot::Effect, Some(Box::new(Probe(0.0)))));
        rig.send(Message::Insert(
            Slot::Instrument,
            Some(Box::new(Probe(0.0))),
        ));
        for frames in [MAX_BLOCK + 1, 32] {
            let out = rig.run(frames, frames);
            assert!(out.iter().step_by(2).all(|s| *s == frames as f32 / 1024.0));
        }
    }

    #[test]
    fn notes_are_sample_accurate_for_any_buffer_size() {
        let beat = FRAMES_PER_BEAT as i64;
        for callback in [1, 37, 128, 512, 4_096, 5_000] {
            let mut rig = Rig::new(&[(BEAT, 2 * BEAT, 60), (2 * BEAT, 3 * BEAT, 60)]);
            rig.send(Message::Play);
            rig.run(4 * FRAMES_PER_BEAT, callback);
            assert_eq!(
                rig.take_log(),
                [
                    (beat, 60, true),
                    (2 * beat, 60, false),
                    (2 * beat, 60, true),
                    (3 * beat, 60, false),
                ],
                "callback size {callback}"
            );
        }
    }

    #[test]
    fn loop_repeats_without_losing_or_doubling_notes() {
        // The loop ends between callback boundaries.
        let loop_end = BEAT + 112;
        let mut rig = Rig::new(&[(0, 100, 60), (BEAT, 2 * BEAT, 62)]);
        rig.send(Message::Loop(Some((0, loop_end))));
        rig.send(Message::Play);
        let laps = 10;
        let lap_frames = loop_end * FRAMES_PER_BEAT as i64 / BEAT;
        let frames = laps * lap_frames as usize - 500;
        rig.run(frames, 333);

        let log = rig.take_log();
        let count = |key, on| log.iter().filter(|e| (e.1, e.2) == (key, on)).count();
        assert_eq!((count(60, true), count(60, false)), (laps, laps));
        // Key 62 outlasts the loop and must be released as each lap ends.
        let releases: Vec<_> = log
            .iter()
            .filter_map(|&(frame, key, on)| (key == 62 && !on).then_some(frame))
            .collect();
        assert_eq!(
            releases,
            (1..laps as i64)
                .map(|lap| lap * lap_frames)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn stop_and_seek_release_held_notes() {
        let mut rig = Rig::new(&[(0, 100 * BEAT, 60)]);
        rig.send(Message::Play);
        rig.run(1_000, 256);
        rig.send(Message::Stop);
        rig.run(2_000, 256);
        let log = rig.take_log();
        assert_eq!((log[0].2, log[1].2, log.len()), (true, false, 2));

        rig.send(Message::Seek(0));
        rig.send(Message::Play);
        rig.run(1_000, 256);
        rig.send(Message::Seek(50 * BEAT));
        rig.run(1_000, 256);
        let log = rig.take_log();
        assert_eq!((log[0].2, log[1].2, log.len()), (true, false, 2));
    }

    #[test]
    fn stop_returns_to_where_it_was_pressed() {
        let mut rig = Rig::new(&[]);
        rig.send(Message::Play);
        rig.run(1_000, 250);
        let pressed_at = rig.renderer.position;
        rig.send(Message::Stop);
        rig.run(1_000, 250);
        assert_eq!(rig.renderer.state, State::Stopped);
        assert_eq!(rig.renderer.position, pressed_at);
        rig.run(1_000, 250);
        assert_eq!(rig.renderer.position, pressed_at);
    }

    #[test]
    fn stopping_right_before_a_note_does_not_lose_it() {
        // At 120 bpm a tick is 25 frames, and the position after 1875 blocks of
        // 256 frames is a rounding error past the note, which is still due.
        let note = 20 * BEAT;
        for fade in [0, 1, 1_000] {
            let mut rig = Rig::new(&[]);
            let mut project = schedule(&[(note, note + BEAT, 60)]);
            project.bpm = Bpm::new(120.0).unwrap();
            rig.send(Message::Schedule(project));
            rig.run(1, 1);
            let _ = rig.garbage.pop();
            rig.send(Message::Play);
            rig.run(1_875 * 256, 256);
            assert!(rig.renderer.position > note as f64);
            assert_eq!(rig.take_log(), []);
            rig.send(Message::Stop);
            rig.run(fade, 1);
            rig.send(Message::Play);
            rig.run(256, 256);
            assert_eq!(rig.take_log().len(), 1, "{fade} frames after stopping");
        }
    }

    #[test]
    fn a_dense_chord_never_leaves_a_stuck_note() {
        let all_keys: Vec<_> = (0..128).map(|k| (0, 10, k)).collect();
        let mut rig = Rig::new(&all_keys);
        rig.send(Message::Play);
        rig.run(4_096, 512);
        let log = rig.take_log();
        assert_eq!(log.iter().filter(|e| e.2).count(), 128);
        assert_eq!(log.iter().filter(|e| !e.2).count(), 128);
    }

    #[test]
    fn replaced_objects_come_back_instead_of_being_dropped() {
        let mut rig = Rig::new(&[]);
        rig.run(64, 64);
        // Two objects to retire, but the garbage ring holds one.
        rig.send(Message::Insert(Slot::Instrument, None));
        rig.send(Message::Schedule(schedule(&[])));
        rig.run(64, 64);
        assert_eq!(*rig.drops.lock().unwrap(), 0);
        assert!(matches!(rig.garbage.pop(), Ok(Garbage::Processor(_))));
        assert_eq!(*rig.drops.lock().unwrap(), 1);
        rig.run(64, 64);
        assert!(matches!(rig.garbage.pop(), Ok(Garbage::Schedule(_))));
    }

    #[test]
    fn tones_sound_only_inside_their_clips() {
        let mut rig = Rig::new(&[]);
        let mut with_tone = schedule(&[]);
        with_tone.tones.push(ToneTrack {
            hz: 220.0,
            clips: vec![(BEAT, 2 * BEAT)],
        });
        rig.send(Message::Schedule(with_tone));
        rig.run(64, 64);
        let _ = rig.garbage.pop();
        rig.send(Message::Play);
        let out = rig.run(3 * FRAMES_PER_BEAT, 480);
        let peak = |beat: usize| {
            out[beat * FRAMES_PER_BEAT * 2..(beat + 1) * FRAMES_PER_BEAT * 2]
                .iter()
                .fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert_eq!(peak(0), 0.0);
        assert!(peak(1) > TONE_GAIN * 0.5);
        assert_eq!(peak(2), 0.0);
    }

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

    /// A rig that plays with the metronome, after `signature` at the start.
    fn metronome_rig(rate: f64, bpm: f64, signature: (u8, u8)) -> Rig {
        let mut rig = Rig::new(&[]);
        rig.renderer.sample_rate = rate;
        rig.renderer.metronome = Metronome::new(rate);
        let mut project = schedule(&[]);
        project.bpm = Bpm::new(bpm).unwrap();
        (project.bars).set(0, TimeSignature::new(signature.0, signature.1));
        rig.send(Message::Schedule(project));
        rig.run(1, 1);
        let _ = rig.garbage.pop();
        rig.send(Message::Metronome(true));
        rig.send(Message::Play);
        rig
    }

    #[test]
    fn the_metronome_stays_exact_in_a_ten_minute_cycle_in_seven_eight() {
        // Beats and laps that are not a whole number of frames, so that any
        // rounding would add up.
        for (rate, bpm, callback) in [
            (44_100.0, 133.0, 256),
            (48_000.0, 97.3, 333),
            (48_000.0, 120.0, 512),
        ] {
            let mut rig = metronome_rig(rate, bpm, (7, 8));
            // Bars 2 and 3.
            rig.send(Message::Loop(Some((BAR, 3 * BAR))));
            rig.send(Message::Seek(BAR));
            let frames = (600.0 * rate) as usize;
            let heard = clicks(&rig.run(frames, callback));
            // An eighth is half a quarter note. A click belongs to the frame
            // during which it is due.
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

    #[test]
    fn the_metronome_marks_bars_and_follows_a_new_signature() {
        let mut rig = metronome_rig(RATE, 125.0, (3, 4));
        let mut project = schedule(&[]);
        project.bars.set(0, TimeSignature::new(3, 4));
        project.bars.set(3 * BEAT, TimeSignature::new(2, 8));
        rig.send(Message::Schedule(project));
        let audio = rig.run(5 * FRAMES_PER_BEAT, 512);
        let half = FRAMES_PER_BEAT / 2;
        assert_eq!(clicks(&audio), [0, 2, 4, 6, 7, 8, 9].map(|n| n * half));

        // The click at the start of a bar has a higher pitch.
        let crossings = |n: usize| {
            let click = &audio[n * half * 2..][..1_000];
            let left: Vec<_> = click.iter().step_by(2).collect();
            (left.windows(2))
                .filter(|w| (*w[0] > 0.0) != (*w[1] > 0.0))
                .count()
        };
        let bar = crossings(0);
        assert_eq!([6, 8].map(crossings), [bar, bar]);
        assert!([2, 4, 7, 9].map(crossings).iter().all(|beat| *beat < bar));
    }

    #[test]
    fn the_metronome_is_silent_when_off_or_stopped() {
        let mut rig = metronome_rig(RATE, 125.0, (4, 4));
        assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)).len(), 2);
        rig.send(Message::Metronome(false));
        assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)), []);
        rig.send(Message::Metronome(true));
        rig.send(Message::Stop);
        assert_eq!(clicks(&rig.run(2 * FRAMES_PER_BEAT, 512)), []);
    }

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
        // The cycle starts with the project, or where 4/4 ends.
        for start in [0, 4 * BEAT] {
            let seen = Arc::default();
            let mut rig = metronome_rig(RATE, 133.0, (4, 4));
            let mut project = schedule(&[]);
            project.bpm = Bpm::new(133.0).unwrap();
            project.bars.set(start, TimeSignature::new(7, 8));
            rig.send(Message::Schedule(project));
            rig.run(1, 1);
            let _ = rig.garbage.pop();
            rig.send(Message::Loop(Some((start, start + 2 * BAR))));
            rig.send(Message::Seek(start));
            rig.send(Message::Insert(
                Slot::Effect,
                Some(Box::new(TransportRecorder(Arc::clone(&seen)))),
            ));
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
            }
            assert!(seen.iter().any(|t| t.bar_start_beats == start + 3.5));
        }
    }

    #[test]
    fn a_plugin_sees_stop_on_the_first_fading_block() {
        let mut rig = Rig::new(&[]);
        let seen = Arc::default();
        rig.send(Message::Insert(
            Slot::Effect,
            Some(Box::new(TransportRecorder(Arc::clone(&seen)))),
        ));
        rig.send(Message::Play);
        rig.run(512, 512);
        rig.send(Message::Stop);
        rig.run(64, 64);

        let blocks = seen.lock().unwrap();
        assert!(blocks[0].playing);
        assert!(!blocks[1].playing);
        assert_eq!(blocks[1].continuous_samples, 512);
    }

    #[test]
    fn overlapping_strikes_release_the_key_before_retriggering_it() {
        let mut rig = Rig::new(&[(0, 480, 64), (160, 640, 64)]);
        rig.send(Message::Play);
        rig.run(1_024, 512);
        assert_eq!(
            rig.take_log(),
            [
                (0, 64, true),
                (240, 64, false),
                (240, 64, true),
                (960, 64, false),
            ]
        );
    }

    #[test]
    fn effects_receive_no_notes_and_stereo_output_maps_to_device_channels() {
        struct Effect;

        impl AudioProcessor for Effect {
            fn process(
                &mut self,
                _: &Transport,
                notes: &[NoteEvent],
                _: Instant,
                left: &mut [f32],
                right: &mut [f32],
            ) {
                assert!(notes.is_empty());
                left.fill(0.25);
                right.fill(0.75);
            }
        }

        let mut rig = Rig::new(&[(0, 30, 64)]);
        rig.send(Message::Insert(Slot::Effect, Some(Box::new(Effect))));
        rig.send(Message::Play);
        let mut mono = [0.0; 4];
        rig.renderer
            .render(&mut mono, 1, Instant::now(), |_, _, _, _| {});
        assert_eq!(mono, [0.5; 4]);
        let mut surround = [1.0; 4];
        rig.renderer
            .render(&mut surround, 4, Instant::now(), |_, _, _, _| {});
        assert_eq!(surround, [0.25, 0.75, 0.0, 0.0]);
    }

    /// Produces NaN and runaway levels.
    struct Broken;

    impl AudioProcessor for Broken {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            l: &mut [f32],
            r: &mut [f32],
        ) {
            l.fill(f32::NAN);
            r.fill(1e30);
            l[0] = f32::MAX;
            r[0] = f32::MAX;
        }
    }

    #[test]
    fn a_broken_instrument_does_not_reach_the_effect() {
        struct FinitenessCheck;
        impl AudioProcessor for FinitenessCheck {
            fn process(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                l: &mut [f32],
                r: &mut [f32],
            ) {
                let is_fine = l.iter().chain(r.iter()).all(|s| s.abs() <= 1_000_000.0);
                l.fill(if is_fine { 0.5 } else { -0.5 });
            }
        }
        let mut rig = Rig::new(&[]);
        rig.send(Message::Insert(
            Slot::Effect,
            Some(Box::new(FinitenessCheck)),
        ));
        rig.send(Message::Insert(Slot::Instrument, Some(Box::new(Broken))));
        let out = rig.run(512, 128);
        assert!(out.iter().step_by(2).all(|s| *s == 0.5));
    }

    #[test]
    fn output_is_finite_and_bounded_whatever_a_plugin_does() {
        let mut rig = Rig::new(&[]);
        rig.send(Message::Insert(Slot::Effect, Some(Box::new(Broken))));
        let out = rig.run(512, 128);
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }

    #[test]
    fn test_synth_is_audible_while_a_note_is_held() {
        let mut rig = Rig::new(&[(0, BEAT, 69)]);
        rig.send(Message::Insert(
            Slot::Instrument,
            Some(Box::new(TestSynth::new(RATE))),
        ));
        rig.run(64, 64);
        let _ = rig.garbage.pop();
        rig.send(Message::Play);
        let out = rig.run(3 * FRAMES_PER_BEAT, 512);
        let peak =
            |range: std::ops::Range<usize>| out[range].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak(0..FRAMES_PER_BEAT) > 0.1);
        assert_eq!(peak(4 * FRAMES_PER_BEAT..out.len()), 0.0);
    }
}
