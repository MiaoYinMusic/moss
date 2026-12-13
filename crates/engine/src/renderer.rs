//! Everything that runs inside the audio callback.
//!
//! # Real-time rules
//!
//! Code in this module must finish before the sound card needs the buffer,
//! typically within a few milliseconds. Anything with unbounded latency is
//! therefore forbidden:
//!
//! * **No allocation and no freeing.** Buffers are allocated on the main thread,
//!   in [`Renderer::new`] and [`Track::new`]. Replaced objects are sent back
//!   through the garbage ring and freed on the main thread.
//! * **No locks.** Messages arrive through a wait-free ring buffer and status
//!   leaves through atomics.
//! * **No logging, and no syscalls**, with one exception: a plugin in a process of
//!   its own is woken up and waited for, but never beyond the callback's
//!   deadline. See [`AudioProcessor::finish`].
//! * **No panics.** Indexing is bounded by the constants below.
//!
//! The renderer knows nothing about the sound card, so tests drive it offline, and
//! so does [`render_offline`](crate::render_offline).
//!
//! # Latency
//!
//! All tracks play the same block of the song at the same time, and those with
//! less latency are delayed afterwards, like the metronome. So everything is heard
//! [`Renderer::latency`] frames later than without any plugins, and the playhead
//! takes that into account.

use std::time::{Duration, Instant};

use moss_model::{Bars, TICKS_PER_QUARTER, Ticks};
use rtrb::{Consumer, Producer};

use crate::clips::{FRAME_EPSILON, Fades, Stretch};
use crate::live::LiveReader;
use crate::metronome::Metronome;
use crate::mixer::{DelayLine, Fader};
use crate::performance::Window;
use crate::plan::{Compiled, Facts, MAX_TRACKS, Plan, PlanTrack, TrackKey, same_clips};
use crate::playhead::{Anchor, Playhead, Run};
use crate::processor::{AudioProcessor, MAX_BLOCK, MAX_LATENCY, Transport};
use crate::track::{Block, Track};

/// How long to wait for one plugin before looking at the others again.
const PATIENCE: Duration = Duration::from_micros(200);

/// If a callback is heard this much earlier or later than right after the last
/// one, in nanoseconds, something went wrong in between.
const GAP: u64 = 5_000_000;

pub(crate) enum Message {
    Plan(Box<Compiled>),
    AddTrack(Box<Track>),
    RemoveTrack(TrackKey),
    Insert(TrackKey, usize, Option<Box<dyn AudioProcessor>>),
    Bypass(TrackKey, usize, bool),
    Play,
    Stop,
    Seek(Ticks),
    /// Plays from that tick, after so many bars of counting in.
    Record(Ticks, u32),
    Loop(Option<(Ticks, Ticks)>),
    Metronome(bool),
    LiveTrack(Option<TrackKey>),
}

/// Objects the audio thread is done with, on their way to being freed.
pub(crate) enum Garbage {
    Plan(#[allow(dead_code, reason = "only dropped")] Box<Compiled>),
    Track(Box<Track>),
    Processor(Box<dyn AudioProcessor>),
}

impl Garbage {
    /// Drops everything else.
    pub fn into_processors(self) -> Vec<Box<dyn AudioProcessor>> {
        match self {
            Self::Plan(_) => Vec::new(),
            Self::Track(track) => track.into_processors().collect(),
            Self::Processor(processor) => vec![processor],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Stopped,
    /// Only the metronome is heard, until playback starts at this tick.
    CountIn(Ticks),
    Playing,
}

/// When a callback happens, in nanoseconds of host time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    pub now: u64,
    /// When the first frame is heard, if no plugin has latency.
    pub heard_at: u64,
    /// Nothing waits for a plugin beyond this.
    pub deadline: Instant,
}

/// The deadline of each block of a callback.
///
/// All blocks share the time of the callback. If each one could take all of it, a
/// plugin that hangs would use it up in the first block, and silence all tracks in
/// the others.
#[derive(Clone, Copy)]
struct Deadlines {
    started: Instant,
    last: Instant,
    frames: usize,
}

impl Deadlines {
    /// For the block that ends after `done` frames.
    fn of_block(&self, done: usize) -> Instant {
        let total = self.last.saturating_duration_since(self.started);
        let share = total.mul_f64(done as f64 / self.frames.max(1) as f64);
        // A loop can leave a block of a few frames. It needs about as long as others.
        let least = Instant::now() + total / 4;
        (self.started + share).max(least).min(self.last)
    }
}

pub(crate) struct Renderer {
    sample_rate: f64,
    inbox: Consumer<Message>,
    garbage: Producer<Garbage>,

    plan: Box<Compiled>,
    /// The capacity never changes.
    tracks: Vec<Box<Track>>,
    /// What a track plays that is no longer in the plan.
    nothing: PlanTrack,
    live_track: Option<TrackKey>,
    live: LiveReader,

    state: State,
    /// Playback since the last jump, and how many frames of it are done.
    ///
    /// Everything that is due during a frame happens on that frame. So the frame
    /// in which a loop ends is the first one of the next lap, and its position
    /// can be a fraction of a frame before the loop start.
    stretch: Stretch,
    frame: u64,
    /// Notes starting at or after this tick have not been played yet. Normally
    /// within [`FRAME_EPSILON`] of the position; just after a loop wraps it is
    /// exactly the loop start.
    notes_from: f64,
    looping: Option<(Ticks, Ticks)>,
    continuous_samples: i64,

    /// What the playhead is told. The beginning of a new run is filled in when its
    /// first block is published.
    run: Run,
    run_is_new: bool,
    /// When the next callback is heard, if nothing goes wrong.
    due_at: Option<u64>,

    latency: usize,
    fades: Fades,
    metronome: Metronome,
    metronome_on: bool,
    metronome_delay: DelayLine,
    master: Fader,
    limit: bool,
    /// The highest level of each channel since the last look, before the limiter.
    peaks: [f32; 2],

    clicks: Box<[[f32; MAX_BLOCK]; 2]>,
    mix: Box<[[f32; MAX_BLOCK]; 2]>,
}

impl Renderer {
    pub fn new(
        sample_rate: f64,
        plan: Box<Compiled>,
        inbox: Consumer<Message>,
        garbage: Producer<Garbage>,
        live: LiveReader,
    ) -> Self {
        let silence = || Box::new([[0.0; MAX_BLOCK]; 2]);
        let mut master = Fader::new(sample_rate);
        master.jump([plan.plan.master_gain; 2]);
        Self {
            sample_rate,
            inbox,
            garbage,
            tracks: Vec::with_capacity(2 * MAX_TRACKS),
            nothing: PlanTrack::default(),
            live_track: None,
            live,
            state: State::Stopped,
            stretch: Stretch {
                origin: 0.0,
                ticks_per_frame: ticks_per_frame(&plan.plan, sample_rate),
            },
            frame: 0,
            notes_from: 0.0,
            looping: None,
            continuous_samples: 0,
            run: Run::default(),
            run_is_new: true,
            due_at: None,
            latency: 0,
            fades: Fades::new(sample_rate),
            metronome: Metronome::new(sample_rate),
            metronome_on: false,
            metronome_delay: DelayLine::new(),
            master,
            limit: true,
            peaks: [0.0; 2],
            clicks: silence(),
            mix: silence(),
            plan,
        }
    }

    /// For a file, which can hold levels that the sound card would cut off.
    pub fn without_limiter(mut self) -> Self {
        self.limit = false;
        self
    }

    /// Project time of the next frame, in ticks. Fractional, because frames do not
    /// fall on ticks.
    fn position(&self) -> f64 {
        self.stretch.tick_at(self.frame)
    }

    /// By how many frames everything is late, because of plugins.
    pub fn latency(&self) -> usize {
        self.latency
    }

    pub fn take_peaks(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.peaks)
    }

    /// How long after playing a key live it is heard, without the latency of
    /// plugins.
    pub fn live_delay_nanos(&self) -> u64 {
        self.live.delay_nanos()
    }

    /// Fills `output`, interleaved, with `channels` samples per frame, and tells
    /// `playhead` when each part of it is heard.
    pub fn render(
        &mut self,
        output: &mut [f32],
        channels: usize,
        timing: Timing,
        playhead: &Playhead,
    ) {
        self.receive();
        let frames = output.len() / channels.max(1);
        self.begin_callback(frames);
        let nanos_per_frame = 1e9 / self.sample_rate;
        let length = (frames as f64 * nanos_per_frame) as u64;
        let due_at = self.due_at.replace(timing.heard_at + length);
        if due_at.is_some_and(|due_at| timing.heard_at.abs_diff(due_at) > GAP) {
            // Nothing was heard in between, so the same position is heard at
            // another time.
            self.start_run();
            // And perhaps the output has a shorter latency now.
            self.live.forget_delay();
        }
        (self.live).receive(timing.now, timing.heard_at, length);
        let deadlines = Deadlines {
            started: Instant::now(),
            last: timing.deadline,
            frames,
        };

        let mut rendered = 0;
        let mut rest = output;
        while rest.len() >= channels && channels > 0 {
            let late = (rendered + self.latency) as f64 * nanos_per_frame;
            self.publish(timing.heard_at + late as u64, playhead);
            let frames = (rest.len() / channels).min(MAX_BLOCK);
            let frames = self.render_block(frames, rendered, timing.heard_at, deadlines);
            let (block, tail) = rest.split_at_mut(frames * channels);
            rest = tail;
            rendered += frames;
            let [left, right] = &*self.mix;
            for ((frame, l), r) in block.chunks_exact_mut(channels).zip(left).zip(right) {
                match frame {
                    [mono] => *mono = (l + r) * 0.5,
                    [first, second, others @ ..] => {
                        *first = *l;
                        *second = *r;
                        others.fill(0.0);
                    }
                    [] => {}
                }
            }
        }
        rest.fill(0.0);
        for track in &mut self.tracks {
            track.publish_peaks();
        }
        self.dismiss_tracks(false);
    }

    /// Does what the app has asked for. This is also called without any audio,
    /// while there is no device.
    pub fn receive(&mut self) {
        // A message can retire one object. If there is no room to send it back,
        // leave the message queued for the next callback.
        while self.garbage.slots() > 0 {
            let Ok(message) = self.inbox.pop() else {
                return;
            };
            match message {
                Message::Plan(new) => self.replace_plan(new),
                Message::AddTrack(track) => self.add_track(track),
                Message::RemoveTrack(key) => {
                    if let Some(track) = self.track(key) {
                        track.leave();
                    }
                }
                Message::Insert(key, slot, new) => {
                    let old = match self.track(key) {
                        Some(track) => track.insert(slot, new),
                        None => new,
                    };
                    if let Some(old) = old {
                        self.retire(Garbage::Processor(old));
                    }
                }
                Message::Bypass(key, slot, bypassed) => {
                    if let Some(track) = self.track(key) {
                        track.set_bypass(slot, bypassed);
                    }
                }
                Message::Play => {
                    if self.state == State::Stopped {
                        self.state = State::Playing;
                        self.run.pass = 0;
                        self.start_run();
                    }
                }
                Message::Stop => self.stop(),
                Message::Seek(tick) => {
                    self.run.seeks += 1;
                    self.leave_place(false);
                    if let State::CountIn(_) = self.state {
                        self.state = State::Playing;
                    }
                    self.go_to(tick as f64, tick as f64);
                    self.start_run();
                }
                Message::Record(tick, bars) => {
                    self.run.seeks += 1;
                    self.leave_place(false);
                    self.state = match bars {
                        0 => State::Playing,
                        _ => State::CountIn(tick),
                    };
                    let start = count_in_start(&self.plan.plan.bars, tick, bars) as f64;
                    self.go_to(start, start);
                    self.run.pass = 0;
                    self.start_run();
                }
                Message::Loop(range) => self.looping = range.filter(|(start, end)| start < end),
                Message::Metronome(on) => self.metronome_on = on,
                Message::LiveTrack(key) => {
                    if key != self.live_track
                        && let Some(old) = self.live_track
                        && let Some(track) = self.track(old)
                    {
                        track.performance.release_live();
                    }
                    self.live_track = key;
                }
            }
        }
    }

    /// Sends back the tracks that have left the plan and faded out, or all that
    /// have left it.
    pub fn dismiss_tracks(&mut self, at_once: bool) {
        while self.garbage.slots() > 0
            && let Some(i) = (self.tracks.iter())
                .position(|track| track.is_leaving && (at_once || track.has_faded_out()))
        {
            let track = self.tracks.swap_remove(i);
            self.retire(Garbage::Track(track));
        }
    }

    fn retire(&mut self, object: Garbage) {
        if let Err(rtrb::PushError::Full(object)) = self.garbage.push(object) {
            // Unreachable: `receive` checks for space. Leaking is the only
            // real-time-safe way out if that ever changes.
            std::mem::forget(object);
        }
    }

    fn track(&mut self, key: TrackKey) -> Option<&mut Track> {
        (self.tracks.iter_mut())
            .find(|track| track.key == key && !track.is_leaving)
            .map(|track| &mut **track)
    }

    fn add_track(&mut self, mut track: Box<Track>) {
        if self.tracks.len() == self.tracks.capacity() {
            // Far more than there can be in a plan. Pushing would allocate.
            return self.retire(Garbage::Track(track));
        }
        track.place = self.plan.place_of(track.key);
        if let Some(place) = track.place {
            track.follow(&self.plan.plan.tracks[place]);
        }
        self.tracks.push(track);
    }

    fn replace_plan(&mut self, new: Box<Compiled>) {
        let ticks_per_frame = ticks_per_frame(&new.plan, self.sample_rate);
        let is_new_tempo = ticks_per_frame != self.stretch.ticks_per_frame;
        for track in &mut self.tracks {
            let old = (track.place).map_or(&self.nothing, |place| &self.plan.plan.tracks[place]);
            track.place = match track.is_leaving {
                true => None,
                false => new.place_of(track.key),
            };
            let new = (track.place).map_or(&self.nothing, |place| &new.plan.tracks[place]);
            if self.state == State::Playing {
                let (stretch, frame, fades) = (&self.stretch, self.frame, self.fades);
                if is_new_tempo {
                    // What goes on then is in the middle of a clip and fades in.
                    track.fade_to(&old.clips, &[], stretch, frame, fades);
                } else if !same_clips(&old.clips, &new.clips) {
                    track.fade_to(&old.clips, &new.clips, stretch, frame, fades);
                }
            }
            if track.place.is_some() {
                track.follow(new);
            }
        }
        if is_new_tempo {
            let position = self.position();
            self.stretch.ticks_per_frame = ticks_per_frame;
            self.go_to(position, self.notes_from);
            self.start_run();
        }
        self.master.glide([new.plan.master_gain; 2]);
        let old = std::mem::replace(&mut self.plan, new);
        self.retire(Garbage::Plan(old));
    }

    /// Ends what is playing, and with `stop_live` also what is played live.
    fn leave_place(&mut self, stop_live: bool) {
        for track in &mut self.tracks {
            let plan = (track.place).map_or(&self.nothing, |place| &self.plan.plan.tracks[place]);
            let clips: &[_] = match self.state {
                State::Playing => &plan.clips,
                _ => &[],
            };
            track.fade_to(clips, &[], &self.stretch, self.frame, self.fades);
            track.let_go(stop_live);
        }
    }

    fn go_to(&mut self, position: f64, notes_from: f64) {
        self.stretch.origin = position;
        self.frame = 0;
        self.notes_from = notes_from;
    }

    fn start_run(&mut self) {
        self.run.number += 1;
        self.run_is_new = true;
    }

    fn stop(&mut self) {
        if self.state == State::Stopped {
            // A key can be held all the same.
            for track in &mut self.tracks {
                track.performance.release_live();
            }
            return;
        }
        self.leave_place(true);
        let (position, notes_from) = match self.state {
            State::CountIn(tick) => (tick as f64, tick as f64),
            _ => (self.position(), self.notes_from),
        };
        self.go_to(position, notes_from);
        self.state = State::Stopped;
        self.start_run();
    }

    fn begin_callback(&mut self, frames: usize) {
        let mut latency = 0;
        for track in &mut self.tracks {
            (track.processors()).for_each(|processor| processor.begin_callback(frames));
            track.latency = track.measure_latency();
            if track.place.is_some() {
                latency = latency.max(track.latency);
            }
        }
        let latency = latency.min(MAX_LATENCY);
        if latency != self.latency {
            // The same position is now heard at another time.
            self.latency = latency;
            self.start_run();
        }
    }

    /// Publishes that the next frame is heard at `nanos`.
    fn publish(&mut self, nanos: u64, playhead: &Playhead) {
        let position = self.position();
        if std::mem::take(&mut self.run_is_new) {
            let ticks_per_second = match self.state {
                State::Stopped => 0.0,
                _ => self.stretch.ticks_per_frame * self.sample_rate,
            };
            // After a loop, the position can be a fraction of a frame early.
            let tick = position.max(self.notes_from);
            let early = match ticks_per_second {
                0.0 => 0.0,
                _ => (tick - position) / ticks_per_second * 1e9,
            };
            self.run = Run {
                nanos: nanos + early as u64,
                tick,
                ticks_per_second,
                ..self.run
            };
        }
        playhead.publish(Anchor {
            host_nanos: nanos,
            ticks: position,
            run: self.run,
        });
    }

    /// Renders up to `max_frames` into `mix`, stopping early at the loop end and
    /// at the end of the count-in. Returns the number of frames, at least one.
    fn render_block(
        &mut self,
        max_frames: usize,
        rendered: usize,
        heard_at: u64,
        deadlines: Deadlines,
    ) -> usize {
        let per_frame = self.stretch.ticks_per_frame;
        let position = self.position();
        // Where playback turns, and where it goes on. Only a playhead that is
        // before the loop end wraps. One placed after it plays on.
        let turn = match (self.state, self.looping) {
            (State::Playing, Some((start, end))) if position < end as f64 => Some((end, start)),
            (State::CountIn(start), _) => Some((start, start)),
            _ => None,
        };
        let turn = turn.map(|(end, start)| (end as f64, start as f64));
        let frames = match turn {
            Some((end, _)) => {
                let until_end = (end - position) / per_frame + FRAME_EPSILON;
                (until_end as usize).clamp(1, max_frames)
            }
            None => max_frames,
        };
        let next = self.stretch.tick_at(self.frame + frames as u64);
        // It turns within the frame after this block.
        let turn = turn.filter(|(end, _)| *end < next + per_frame * (1.0 - FRAME_EPSILON));
        let until = match turn {
            Some((end, _)) => end,
            None => next - FRAME_EPSILON * per_frame,
        };

        let deadline = deadlines.of_block(rendered + frames);
        self.render_tracks(frames, until, (heard_at, rendered), deadline);
        self.render_clicks(frames, until);
        self.mix_tracks(frames);

        self.continuous_samples += frames as i64;
        if self.state != State::Stopped {
            self.frame += frames as u64;
            self.notes_from = until;
            if let Some((end, start)) = turn {
                if self.state == State::Playing {
                    self.leave_place(false);
                    self.run.pass = self.run.pass.saturating_add(1);
                    self.start_run();
                }
                self.state = State::Playing;
                self.go_to(start + (next - end), start);
            }
        }
        frames
    }

    /// What plugins are told about the block.
    fn transport(&self) -> Transport {
        let per_frame = self.stretch.ticks_per_frame;
        let position = match self.state {
            // They are not meant to play yet, and some cannot count below zero.
            State::CountIn(start) => start as f64,
            _ => self.position(),
        };
        // The bar that begins within the first frame counts already, as it does
        // for notes and clicks. After a loop, the position can be that early.
        let first = position + per_frame * (1.0 - FRAME_EPSILON);
        let bar = self.plan.plan.bars.at(first as Ticks);
        let position = position.max(bar.start as f64);
        let beats = |ticks: f64| ticks / TICKS_PER_QUARTER as f64;
        Transport {
            playing: self.state == State::Playing,
            bpm: self.plan.plan.bpm.get(),
            position_beats: beats(position),
            time_signature: (bar.signature.beats(), bar.signature.unit()),
            bar_start_beats: beats(bar.start as f64),
            position_samples: (position / per_frame).round() as i64,
            continuous_samples: self.continuous_samples,
            loop_beats: (self.looping).map(|(start, end)| (beats(start as f64), beats(end as f64))),
        }
    }

    /// Lets every track play the block. Afterwards it is in their buffers. It begins
    /// `callback.1` frames after a callback that is heard at `callback.0`.
    fn render_tracks(
        &mut self,
        frames: usize,
        until: f64,
        callback: (u64, usize),
        deadline: Instant,
    ) {
        let transport = self.transport();
        let playing = self.state == State::Playing;
        let block = Block {
            transport: &transport,
            frames,
            deadline,
            stretch: &self.stretch,
            from: playing.then_some(self.frame),
            fades: self.fades,
        };
        let live = (self.live).take(callback.0, self.sample_rate, callback.1, frames);
        let (stretch, frame) = (self.stretch, self.frame as i64);
        for track in &mut self.tracks {
            let (plan, facts) = match track.place {
                Some(place) => (&self.plan.plan.tracks[place], self.plan.facts[place]),
                None => (&self.nothing, Facts::default()),
            };
            let window = playing.then_some(Window {
                from: self.notes_from,
                until,
                offset_of: |tick| frame_in_block(&stretch, tick, frame, frames) as u32,
            });
            let is_live = self.live_track == Some(track.key) && !track.is_leaving;
            let live = if is_live { live } else { &[] };
            track.start(plan, facts, window, live, &block);
        }

        // All first processors are at work now. Look after whichever is done.
        let mut patience = Instant::now();
        loop {
            let mut waiting = 0;
            for track in &mut self.tracks {
                waiting += usize::from(!track.go_on(&block, patience));
            }
            patience = match waiting {
                0 => return,
                1 => deadline,
                _ => deadline.min(Instant::now() + PATIENCE),
            };
        }
    }

    /// Clicks on every beat in `notes_from..until`.
    fn render_clicks(&mut self, frames: usize, until: f64) {
        let [left, right] = &mut *self.clicks;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        left.fill(0.0);
        right.fill(0.0);
        let bars = &self.plan.plan.bars;
        let next_beat = |tick: f64| match self.state {
            State::Playing if self.metronome_on => {
                let beat = bars.next_beat(tick);
                Some((beat.start, beat.opens_bar))
            }
            State::CountIn(start) => Some(next_count(bars, start, tick)),
            _ => None,
        };
        let mut done = 0;
        let mut from = self.notes_from;
        while let Some((tick, opens_bar)) = next_beat(from)
            && (tick as f64) < until
        {
            let frame = frame_in_block(&self.stretch, tick, self.frame as i64, frames).max(done);
            (self.metronome).add_to(&mut left[done..frame], &mut right[done..frame]);
            self.metronome.strike(opens_bar);
            done = frame;
            from = (tick + 1) as f64;
        }
        (self.metronome).add_to(&mut left[done..], &mut right[done..]);
        self.metronome_delay.process(self.latency, left, right);
    }

    fn mix_tracks(&mut self, frames: usize) {
        for channel in &mut *self.mix {
            channel[..frames].fill(0.0);
        }
        for track in &mut self.tracks {
            let delay = self.latency.saturating_sub(track.latency);
            track.mix_into(delay, &mut self.mix, frames);
        }
        let [left, right] = &mut *self.mix;
        (self.master).apply(&mut left[..frames], &mut right[..frames]);
        for (channel, (mix, clicks)) in self.mix.iter_mut().zip(&*self.clicks).enumerate() {
            for (sample, click) in mix[..frames].iter_mut().zip(clicks) {
                *sample += click;
                if !sample.is_finite() {
                    *sample = 0.0;
                }
                self.peaks[channel] = self.peaks[channel].max(sample.abs());
                if self.limit {
                    // Protects the speakers from a plugin with runaway levels.
                    *sample = sample.clamp(-1.0, 1.0);
                }
            }
        }
    }

    /// Takes back all processors, for whoever may drop them.
    pub fn into_processors(self) -> Vec<Box<dyn AudioProcessor>> {
        (self.tracks.into_iter())
            .flat_map(|track| track.into_processors())
            .collect()
    }
}

fn ticks_per_frame(plan: &Plan, sample_rate: f64) -> f64 {
    plan.bpm.samples_per_tick(sample_rate).recip()
}

/// The frame of a block in which `tick` is due. The block has `frames` frames, and
/// its first one is number `from` in its stretch.
fn frame_in_block(stretch: &Stretch, tick: Ticks, from: i64, frames: usize) -> usize {
    let frame = stretch.frame_of(tick as f64).saturating_sub(from);
    frame.clamp(0, frames as i64 - 1) as usize
}

/// Where the playhead starts when it counts in before `tick`. Can be negative.
pub(crate) fn count_in_start(bars: &Bars, tick: Ticks, count: u32) -> Ticks {
    tick - Ticks::from(count) * bars.at(tick).signature.bar_length()
}

/// The first beat at or after `from` while counting in to `start`, and whether it
/// opens a bar. The beats are those of the bar at `start`, continued backwards.
fn next_count(bars: &Bars, start: Ticks, from: f64) -> (Ticks, bool) {
    let bar = bars.at(start);
    let length = bar.signature.beat_length();
    let beat = ((from - bar.start as f64) / length as f64).ceil() as Ticks;
    let opens_bar = beat.rem_euclid(bar.signature.beats().into()) == 0;
    (bar.start + beat * length, opens_bar)
}

#[cfg(test)]
mod tests;
