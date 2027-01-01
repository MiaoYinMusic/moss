//! Everything that runs inside the audio callback.
//!
//! # Real-time rules
//!
//! Code in this module must finish before the sound card needs the buffer,
//! typically within a few milliseconds. Anything with unbounded latency is
//! therefore forbidden:
//!
//! * **No allocation and no freeing.** Buffers are prepared on the main thread.
//!   Replaced objects go back through the garbage ring to be freed there.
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
//! # Files on several cores
//!
//! For a file, [`helpers`] can play our own devices of several tracks at once. Everything that
//! touches more than one track stays with the thread that renders, in the order of the tracks. So
//! the number of threads changes no sample. The sound card has no helpers.
//!
//! # Latency
//!
//! Each input waits for its slowest source. The final mix does the same,
//! including the metronome. So everything is heard
//! [`Renderer::latency`] frames later than without any plugins, and the playhead
//! takes that into account.

pub(super) mod automation;
pub(super) mod clips;
pub(super) mod graph;
mod helpers;
pub(super) mod live_input;
pub(super) mod metronome;
pub(super) mod midi_performance;
pub(super) mod mixer;
pub(super) mod note_path;
pub(super) mod routing;
pub(super) mod track;

use std::cmp::Reverse;
use std::thread;
use std::time::{Duration, Instant};

use moss_project_model::{Bars, TICKS_PER_QUARTER, Ticks, Weight};
use rtrb::{Consumer, Producer};

use crate::engine::playback_plan::{Compiled, Facts, MAX_TRACKS, PlanTrack, TrackKey};
use crate::engine::playhead::{Anchor, Playhead, Run};
use crate::processor::{AudioProcessor, MAX_BLOCK, MAX_LATENCY, Transport};
use crate::renderer::automation::{Automation, TrackState};
use crate::renderer::clips::{FRAME_EPSILON, Fades, Stretch};
use crate::renderer::helpers::{Helpers, Items};
use crate::renderer::live_input::{Destinations, LiveReader};
use crate::renderer::metronome::Metronome;
use crate::renderer::midi_performance::{Scratch, Window};
use crate::renderer::mixer::{DelayLine, Fader};
use crate::renderer::track::{Block, Stereo, Track};
use crate::voice_chat::VoiceReader;

/// How long to wait for one plugin before looking at the others again.
const PATIENCE: Duration = Duration::from_micros(200);

/// If a callback is heard this much earlier or later than right after the last
/// one, in nanoseconds, something went wrong in between.
const GAP: u64 = 5_000_000;

pub(crate) enum Message {
    Plan(Box<Compiled>),
    AddTrack(Box<Track>),
    RemoveTrack(TrackKey),
    Instrument(TrackKey, u64, Option<Box<dyn AudioProcessor>>),
    Insert(TrackKey, usize, Option<Box<dyn AudioProcessor>>),
    Bypass(TrackKey, usize, bool),
    Curves(TrackKey, usize),
    Preview(Option<Box<dyn AudioProcessor>>),
    Play,
    Stop(u64),
    Tail,
    Seek(Ticks),
    /// Plays from that tick, after so many bars of counting in.
    Record(Ticks, u32),
    Loop(Option<(Ticks, Ticks)>),
    Metronome(bool),
    LiveTracks(Destinations),
    ResetInput,
    Input(Box<crate::devices::monitor::Reader>),
    Monitor(
        TrackKey,
        Option<crate::devices::monitor::Selection>,
        Option<DelayLine>,
    ),
}

/// Objects the audio thread is done with, on their way to being freed.
pub(crate) enum Garbage {
    Destinations(Destinations),
    Input(Box<crate::devices::monitor::Reader>),
    Plan(#[allow(dead_code, reason = "only dropped")] Box<Compiled>),
    MonitorHistory(#[allow(dead_code, reason = "only dropped")] DelayLine),
    Track(Box<Track>),
    Processor(Box<dyn AudioProcessor>),
}

impl Garbage {
    /// Drops everything else.
    pub fn into_processors(self) -> Vec<Box<dyn AudioProcessor>> {
        match self {
            Self::Plan(_) | Self::MonitorHistory(_) => Vec::new(),
            Self::Destinations(old) => {
                drop(old);
                Vec::new()
            }
            Self::Input(reader) => {
                drop(reader);
                Vec::new()
            }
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

fn now() -> Instant {
    #[cfg(test)]
    if let Some(time) = tests::CLOCK.get() {
        return time;
    }
    Instant::now()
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
        let least = now() + total / 4;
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
    /// Plan index to audio track, rebuilt after additions and removals.
    indices: Vec<usize>,
    inputs: Vec<Inputs>,
    ready: Vec<usize>,
    waiting: Vec<usize>,
    /// Only for a file.
    helpers: Option<Helpers>,
    /// The tracks that they share.
    wave: Vec<usize>,
    empty: TrackState,
    scratch: Scratch,
    /// What a track plays that is no longer in the plan.
    nothing: PlanTrack,
    destinations: Destinations,
    live_events: Vec<crate::NoteEvent>,
    overflow: u64,
    live: LiveReader,
    input: Option<Box<crate::devices::monitor::Reader>>,
    monitored: Box<Stereo>,
    preview: Option<Box<dyn AudioProcessor>>,
    preview_last: [f32; 2],
    preview_tail: [f32; 2],
    /// It only travels along, to be wherever the output is.
    voice: Option<VoiceReader>,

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
    /// The first automation value of a lap belongs to the loop start,
    /// even if its sample begins a fraction of a frame earlier.
    automation_from: f64,
    looping: Option<(Ticks, Ticks)>,
    continuous_samples: i64,
    /// See [`with_lead_in`](Self::with_lead_in).
    leads_in: bool,
    /// How many frames the song has stood still at this place.
    waited: u64,

    /// What the playhead is told. The beginning of a new run is filled in when its
    /// first block is published.
    run: Run,
    run_is_new: bool,
    /// When the next callback is heard, if nothing goes wrong.
    due_at: Option<u64>,

    latency: usize,
    /// For how many frames all tracks have kept their sound.
    remembered: usize,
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

#[derive(Default, Clone, Copy)]
struct Inputs {
    first: Option<(usize, usize)>,
    count: usize,
}

impl Inputs {
    fn mix(
        &self,
        before: &mut [Box<Track>],
        after: &mut [Box<Track>],
        (mix, mut monitored): (&mut Stereo, Option<&mut Stereo>),
        plan: &Compiled,
        nothing: &PlanTrack,
        frames: usize,
    ) {
        let mut input = self.first;
        while let Some((j, edge)) = input {
            // The destination is borrowed separately. The graph never
            // contains a connection from a track to itself.
            let source = if j < before.len() {
                &mut before[j]
            } else {
                &mut after[j - before.len() - 1]
            };
            input = source.routes.edges[edge].next;
            let from = source.place.map_or(nothing, |p| &plan.plan.tracks[p]);
            source.mix_into(
                edge,
                from,
                &plan.timeline,
                (mix, monitored.as_deref_mut()),
                frames,
            );
        }
    }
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
            indices: vec![usize::MAX; MAX_TRACKS],
            inputs: vec![Inputs::default(); 2 * MAX_TRACKS + 1],
            ready: Vec::with_capacity(2 * MAX_TRACKS),
            waiting: Vec::with_capacity(2 * MAX_TRACKS),
            helpers: None,
            wave: Vec::new(),
            empty: TrackState::default(),
            scratch: Scratch::new(),
            nothing: PlanTrack::default(),
            destinations: Destinations::default(),
            live_events: Vec::with_capacity(crate::renderer::midi_performance::MAX_LIVE),
            overflow: 0,
            input: None,
            monitored: silence(),
            preview: None,
            preview_last: [0.; 2],
            preview_tail: [0.; 2],
            voice: None,
            live,
            state: State::Stopped,
            stretch: Stretch {
                origin: 0.0,
                tempo: plan.plan.tempo.clone(),
                rate: sample_rate,
            },
            frame: 0,
            notes_from: 0.0,
            automation_from: 0.0,
            looping: None,
            continuous_samples: 0,
            leads_in: false,
            waited: 0,
            run: Run::default(),
            run_is_new: true,
            due_at: None,
            latency: 0,
            remembered: 0,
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

    /// Until it plays, plugins are told that it does, and hear nothing. Some let
    /// their filters and oscillators settle only then: a first note that comes
    /// together with the start would have a thump of its own. Behind the song they
    /// are told so as well.
    pub fn with_lead_in(mut self) -> Self {
        self.leads_in = true;
        self
    }

    /// For a file: so many more threads play our own devices. The sound stays the same.
    pub fn with_helpers(mut self, count: usize) -> Self {
        if count > 0 {
            self.helpers = Some(Helpers::new(count));
            self.wave.reserve(self.waiting.capacity());
        }
        self
    }

    /// For an output. A file never has a call in it.
    pub fn with_voice(mut self, voice: VoiceReader) -> Self {
        self.voice = Some(voice);
        self
    }

    /// Adds what is said in a call to what [`render`](Self::render) has made.
    pub fn add_voice(&mut self, output: &mut [f32], channels: usize, now: u64) {
        if let Some(voice) = &mut self.voice {
            voice.add_to(output, channels, now);
        }
    }

    /// Project time of the next frame, in ticks. Fractional, because frames do not
    /// fall on ticks.
    pub(crate) fn position(&self) -> f64 {
        self.stretch.tick_at(self.frame)
    }

    /// By how many frames everything is late, because of plugins.
    pub fn latency(&self) -> usize {
        self.latency
    }

    pub fn take_peaks(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.peaks)
    }

    /// Live notes traverse the compensated graph like the notes of the plan.
    pub fn live_delay_nanos(&self) -> u64 {
        self.live.delay_nanos() + (self.latency as f64 * 1e9 / self.sample_rate).round() as u64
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
        self.render_with(output, channels, timing, playhead, |_, _, _| {});
    }

    /// Lets an offline render read processor outputs before the next block replaces them.
    pub(crate) fn render_with(
        &mut self,
        output: &mut [f32],
        channels: usize,
        timing: Timing,
        playhead: &Playhead,
        mut capture: impl FnMut(&mut Self, usize, usize),
    ) {
        // A strike arriving after we read the route changes might already
        // belong to the next route. Snapshot the queue first.
        let until = self.live.next();
        self.receive();
        let overflow = self.live.overflow();
        if overflow > self.overflow {
            self.overflow = overflow;
            for track in &mut self.tracks {
                let p = &mut track.performance;
                p.first_live = p.first_live.max(overflow);
                p.release_live();
            }
        }
        let frames = output.len() / channels.max(1);
        self.begin_callback(frames, timing.now);
        let nanos_per_frame = 1e9 / self.sample_rate;
        let length = (frames as f64 * nanos_per_frame) as u64;
        let due_at = self.due_at.replace(timing.heard_at + length);
        if due_at.is_some_and(|due_at| timing.heard_at.abs_diff(due_at) > GAP) {
            // Nothing was heard in between, so the same position is heard at
            // another time.
            self.start_run();
            // And perhaps the output has a shorter latency now.
            self.live.forget_delay();
            if let Some(input) = &mut self.input {
                input.reset();
            }
        }
        (self.live).receive(timing.now, timing.heard_at, length, until);
        let deadlines = Deadlines {
            started: now(),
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
            capture(self, rendered, frames);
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
                Message::Instrument(key, first, new) => {
                    let old = match self.track(key) {
                        Some(track) => {
                            track.performance.first_live = first;
                            track.insert(0, new)
                        }
                        None => new,
                    };
                    if let Some(old) = old {
                        self.retire(Garbage::Processor(old));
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
                Message::Curves(key, slot) => {
                    if let Some(track) = self.track(key) {
                        track.send_curves_again(slot);
                    }
                }
                Message::Preview(new) => self.replace_preview(new),
                Message::Play => {
                    if self.state == State::Stopped {
                        for track in &mut self.tracks {
                            track.begin_to_play();
                        }
                        self.state = State::Playing;
                        self.run.pass = 0;
                        self.start_run();
                    }
                }
                Message::Stop(first) => {
                    self.replace_preview(None);
                    for track in &mut self.tracks {
                        track.performance.first_live = first;
                    }
                    self.stop(false);
                }
                Message::Tail => self.stop(true),
                Message::Seek(tick) => {
                    self.run.seeks += 1;
                    self.leave_place(false, false);
                    if let State::CountIn(_) = self.state {
                        self.state = State::Playing;
                    }
                    self.go_to(tick as f64, tick as f64);
                    self.start_run();
                }
                Message::Record(tick, bars) => {
                    self.run.seeks += 1;
                    self.leave_place(false, false);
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
                Message::ResetInput => self.reset_input(),
                Message::Input(reader) => {
                    if let Some(old) = self.input.replace(reader) {
                        self.retire(Garbage::Input(old));
                    }
                    for track in &mut self.tracks {
                        track.monitor.disconnect();
                        track.monitor.select(None);
                    }
                }
                Message::Monitor(key, source, mut history) => {
                    if let Some(track) = self.track(key) {
                        track.monitor.select(source);
                        if track.detector_delay.is_none() {
                            track.detector_delay = history.take();
                        }
                    }
                    if let Some(unused) = history {
                        self.retire(Garbage::MonitorHistory(unused));
                    }
                }
                Message::LiveTracks(new) => {
                    for track in &mut self.tracks {
                        track.performance.listen(new.current(track.key));
                    }
                    let old = std::mem::replace(&mut self.destinations, new);
                    self.retire(Garbage::Destinations(old));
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
            let track = self.tracks.remove(i);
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

    pub(crate) fn track(&mut self, key: TrackKey) -> Option<&mut Track> {
        (self.tracks.iter_mut())
            .find(|track| track.key == key && !track.is_leaving)
            .map(|track| &mut **track)
    }

    fn add_track(&mut self, mut track: Box<Track>) {
        if self.tracks.len() == self.tracks.capacity() {
            // Far more than there can be in a plan. Pushing would allocate.
            return self.retire(Garbage::Track(track));
        }
        track
            .performance
            .listen(self.destinations.current(track.key));
        track.place = self.plan.place_of(track.key);
        if track.place.is_some() {
            track.follow(&self.nothing, &mut self.plan, self.notes_from);
        }
        // A bounce adds tracks in key order. Keep that order here too:
        // floating-point sums on a bus must not depend on who edited first.
        let i = self.tracks.partition_point(|t| t.key <= track.key);
        self.tracks.insert(i, track);
    }

    fn replace_plan(&mut self, mut new: Box<Compiled>) {
        new.timeline.inherit(&mut self.plan.timeline);
        let is_new_tempo = self.plan.plan.tempo != new.plan.tempo;
        let position = self.position();
        let from = position.max(self.notes_from);
        for track in &mut self.tracks {
            let old = (track.place).map_or(&self.nothing, |place| &self.plan.plan.tracks[place]);
            let previous = track.place;
            track.place = match track.is_leaving {
                true => None,
                false => new.place_of(track.key),
            };
            if let (Some(i), Some(j)) = (track.place, previous)
                && new.plan.tracks[i].midi_fx.is_none()
                && let Some(player) = &self.plan.states[j].midi
            {
                track.performance.bypass(player);
            }
            track.follow(old, &mut new, from);
            if track.place.is_none() && previous.is_some_and(|p| self.plan.graph.nodes[p].has_input)
            {
                // A removed bus has lost its sources too.
                for route in &mut track.routes.edges {
                    route.held = true;
                }
            }
            if let (Some(i), Some(j)) = (track.place, previous) {
                new.states[i].inherit(&new.plan.tracks[i], &mut self.plan.states[j], old);
            }
            // The incoming side of a cross can already be audible when a
            // plan changes just before the region's nominal start.
            let margin = previous
                .map_or(0, |p| self.plan.facts[p].cross_margin)
                .max(track.place.map_or(0, |p| new.facts[p].cross_margin));
            let new = (track.place).map_or(&self.nothing, |place| &new.plan.tracks[place]);
            if self.state == State::Playing {
                // With a new tempo playback starts a new stretch. Clips
                // already in progress will fade in by themselves.
                track.fade_to(
                    old,
                    (!is_new_tempo).then_some(new),
                    &self.stretch,
                    self.frame,
                    Fades {
                        margin,
                        ..self.fades
                    },
                );
            }
        }
        self.master.glide([new.plan.master_gain; 2]);
        let old = std::mem::replace(&mut self.plan, new);
        // Even equal maps can have different owners. Release the old reference
        // while the outgoing plan still holds it.
        self.set_clock();
        if is_new_tempo {
            self.go_to(position, self.notes_from);
            self.start_run();
        }
        self.retire(Garbage::Plan(old));
    }

    /// Ends what is playing, and with `stop_live` also what is played live.
    fn leave_place(&mut self, stop_live: bool, tail: bool) {
        for track in &mut self.tracks {
            let plan = (track.place).map_or(&self.nothing, |place| &self.plan.plan.tracks[place]);
            if self.state == State::Playing {
                let margin = track.place.map_or(0, |p| self.plan.facts[p].cross_margin);
                track.fade_to(
                    plan,
                    None,
                    &self.stretch,
                    self.frame,
                    Fades {
                        margin,
                        ..self.fades
                    },
                );
            }
            track.let_go(stop_live, tail);
        }
    }

    fn set_clock(&mut self) {
        let tempo = &self.plan.plan.tempo;
        self.stretch.tempo = match self.state {
            State::CountIn(start) => tempo.bpm_at(start as f64).into(),
            _ => tempo.clone(),
        };
    }

    fn go_to(&mut self, position: f64, notes_from: f64) {
        self.set_clock();
        self.stretch.origin = position;
        (self.frame, self.waited) = (0, 0);
        self.notes_from = notes_from;
        self.automation_from = notes_from;
    }

    fn start_run(&mut self) {
        self.run.number += 1;
        self.run_is_new = true;
    }

    fn replace_preview(&mut self, new: Option<Box<dyn AudioProcessor>>) {
        if let Some(mut old) = std::mem::replace(&mut self.preview, new) {
            self.preview_tail = self.preview_last;
            old.silence();
            self.retire(Garbage::Processor(old));
        }
    }

    fn stop(&mut self, tail: bool) {
        if self.state == State::Stopped {
            // A key can be held all the same.
            for track in &mut self.tracks {
                track.performance.release_live();
            }
            return;
        }
        self.leave_place(true, tail);
        let (position, notes_from) = match self.state {
            State::CountIn(tick) => (tick as f64, tick as f64),
            _ => (self.position(), self.notes_from),
        };
        self.state = State::Stopped;
        self.go_to(position, notes_from);
        self.start_run();
    }

    pub fn reset_input(&mut self) {
        if let Some(input) = &mut self.input {
            input.reset();
            input
                .status
                .changed
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn begin_callback(&mut self, frames: usize, now: u64) {
        if let Some(player) = &mut self.preview {
            player.begin_callback(frames);
        }
        self.indices[..self.plan.plan.tracks.len()].fill(usize::MAX);
        let enabled = self.input.as_ref().is_some_and(|r| r.enabled());
        let mut listening = false;
        let final_mix = self.tracks.len();
        self.inputs[..=final_mix].fill(Inputs::default());
        for (index, track) in self.tracks.iter_mut().enumerate() {
            let selected = track
                .monitor
                .selection
                .filter(|_| enabled && !track.is_leaving);
            track.monitor.on =
                selected.is_some_and(|s| !s.stopped_only || self.state != State::Playing);
            if selected.is_some()
                && !track.monitor.on
                && let Some((left, right)) =
                    track.place.and_then(|p| self.plan.plan.tracks[p].punch)
            {
                // The reader runs from the beginning, so that nothing is missing at the left
                // end. The strip is live only near the range, on either side of a jump. What
                // is heard is decided frame by frame.
                listening = true;
                let near = (2 * frames + track.input_time()) as f64;
                // A frame can span different numbers of ticks on either side of a jump.
                let here = self.frame as f64;
                let (early, late) = (here - near, here + near);
                let frame = |tick| self.stretch.frames(tick as f64);
                let [left, right] = [left, right].map(frame);
                let touches = |from, to| from < right && to > left;
                track.monitor.on = touches(early, late)
                    || self.looping.is_some_and(|(start, end)| {
                        let [start, end] = [start, end].map(frame);
                        let length = end - start;
                        // After a jump the position can be a fraction of a frame early.
                        late >= end && touches(start, late - length)
                            || early < start && start <= here + 1. && touches(early + length, end)
                    });
            }
            if !track.monitor.on && self.state == State::Playing && self.frame == 0 {
                // The regions begin here too, and must keep their first attack.
                track.monitor.release_regions();
            }
            track.carries_input = track.monitor.active();
            listening |= track.carries_input;
            track.measure_latency(frames);
            track.routes.prune();
            if let Some(place) = track.place {
                self.indices[place] = index;
            }
        }

        if let Some(input) = &mut self.input {
            input.begin(frames, self.sample_rate, now, listening);
        }
        let mut latency = 0;
        for &place in &self.plan.graph.order {
            let i = self.indices[place];
            if i == usize::MAX {
                continue;
            }
            let track = &mut self.tracks[i];
            track.latency = (track.latency + track.arrival).min(MAX_LATENCY);
            let end = track.latency;
            let live = track.carries_input;
            let node = &self.plan.graph.nodes[place];
            if !node.detectors.is_empty() {
                let instrument = track.before_slot(1);
                track.needs_history |= node.detectors.iter().any(|&(_, slot)| slot != 0);
                for &(to, slot) in &node.detectors {
                    let j = self.indices[to];
                    if let Some(target) = self.tracks.get_mut(j) {
                        if slot == 0 {
                            target.arrival = target.arrival.max(instrument);
                        } else {
                            target.arrival = target
                                .arrival
                                .max(end.saturating_sub(target.before_slot(slot)));
                        }
                        self.inputs[j].count += 1;
                    }
                }
            }
            for edge in &node.edges {
                if let Some(to) = edge.to {
                    if let Some(target) = self.tracks.get_mut(self.indices[to]) {
                        target.arrival = target.arrival.max(end);
                        target.carries_input |= live;
                    }
                } else {
                    latency = latency.max(end);
                }
            }
        }

        // An input must not wait for the slowest plug-in of the song, so what it
        // goes through waits before it instead of behind it. It stays that way:
        // playback sounds the same, and moving the wait back would repeat a part.
        let can_wait = self.state != State::Playing || self.remembered >= latency;
        let mut waits = false;
        for track in &mut self.tracks {
            track.moved = 0;
            waits |= track.waits_first || track.carries_input;
        }
        if waits {
            // Work backwards so a chain of buses can pass all of it back.
            for &place in self.plan.graph.order.iter().rev() {
                let i = self.indices[place];
                let Some(track) = self.tracks.get(i) else {
                    continue;
                };
                let is_new = !track.waits_first;
                if is_new && !(track.carries_input && (can_wait || track.monitor.active())) {
                    continue;
                }
                let latest = self.plan.graph.nodes[place]
                    .edges
                    .iter()
                    .map(|edge| {
                        edge.to
                            .and_then(|p| self.tracks.get(self.indices[p]))
                            .map_or(latency, |t| t.input_time())
                    })
                    .chain(self.plan.graph.nodes[place].detectors.iter().filter_map(
                        |&(to, slot)| {
                            let target = self.tracks.get(self.indices[to])?;
                            (slot != 0).then(|| target.arrival + target.before_slot(slot))
                        },
                    ))
                    .min()
                    .unwrap_or(latency);
                let track = &mut self.tracks[i];
                let slack = latest.saturating_sub(track.latency);
                track.arrival += slack;
                track.latency += slack;
                track.waits_first = true;
                if is_new {
                    track.moved = slack;
                }
            }
        }
        // With an input at hand, every track keeps its sound, to be able to change
        // its place in the mix without a gap.
        let remember = latency > 0 && self.input.is_some();
        self.remembered = if remember {
            self.remembered.saturating_add(frames)
        } else {
            0
        };
        for track in &mut self.tracks {
            track.needs_history |= remember;
        }
        self.link_inputs(latency);
        if latency != self.latency {
            // The same position is now heard at another time.
            self.latency = latency;
            self.start_run();
        }
    }

    fn link_inputs(&mut self, latency: usize) {
        let final_mix = self.tracks.len();
        // Link the inputs in stable track order, independent of the order
        // in which remote processors finish. The last list is the final mix.
        for i in (0..final_mix).rev() {
            let (before, rest) = self.tracks.split_at_mut(i);
            let (source, after) = rest.split_first_mut().expect("index is in tracks");
            for (e, route) in source.routes.edges.iter_mut().enumerate().rev() {
                let j = route.place.map_or(final_mix, |p| self.indices[p]);
                route.target = if route.held { usize::MAX } else { j };
                if j == usize::MAX || j == i {
                    continue;
                }
                let target = match j {
                    _ if j == final_mix => None,
                    _ if j < i => Some(&before[j]),
                    _ => Some(&after[j - i - 1]),
                };
                let arrival = target.map_or(latency, |target| target.input_time());
                // Until now this waited behind the target. If it still waits as
                // long, it is the same sound, and there is nothing to fade.
                let moved = target.map_or(0, |target| target.moved);
                route.old_delay = route.old_delay.map(|old| (old + moved).min(DelayLine::MAX));
                // The way to an effect can take longer than the one past it.
                route.delay = if source.monitor.active() {
                    0
                } else {
                    arrival.saturating_sub(source.latency)
                };
                source.needs_history |= route.delay > 0 || route.old_delay.unwrap_or(0) > 0;
                route.next = self.inputs[j].first.replace((i, e));
                self.inputs[j].count += usize::from(!route.held);
            }
        }
    }

    /// Publishes that the next frame is heard at `nanos`.
    fn publish(&mut self, nanos: u64, playhead: &Playhead) {
        let position = self.position();
        // Publish each constant part as its own run. The playhead ring and
        // input segments need only numbers, even after this plan is retired.
        let ticks_per_second = match self.state {
            State::Stopped => 0.0,
            _ => self.stretch.per_frame(self.first_tick()) * self.sample_rate,
        };
        if self.run.ticks_per_second != ticks_per_second && !self.run_is_new {
            self.start_run();
        }
        if std::mem::take(&mut self.run_is_new) {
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
        let position = self.position();
        let per_frame = self.stretch.per_frame(position);
        let mut max_frames = max_frames;
        if self.goes_on() || self.state == State::Playing {
            // Plug-ins hear of a new tempo or time signature at the start of a block.
            let first = self.first_tick();
            let mut signatures = self.plan.plan.bars.signatures().map(|(start, _)| start);
            let signature = signatures.find(|start| *start as f64 > first);
            let tempo = self.stretch.tempo.next_change(first);
            if let Some(tick) = signature.into_iter().chain(tempo).min() {
                let left = self.stretch.frame_of(tick as f64) - self.told_frame() as i64;
                max_frames = max_frames.min(left.max(1) as usize);
            }
        }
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
                let until_end = if self.stretch.tempo.constant().is_some() {
                    (end - position) / per_frame
                } else {
                    self.stretch.frames(end) - self.frame as f64
                } + FRAME_EPSILON;
                (until_end as usize).clamp(1, max_frames)
            }
            None => max_frames,
        };
        let next = self.stretch.tick_at(self.frame + frames as u64);
        // It turns within the frame after this block.
        let turn = turn.filter(|(end, _)| {
            let after = if self.stretch.tempo.constant().is_some() {
                next + per_frame * (1.0 - FRAME_EPSILON)
            } else {
                self.stretch
                    .at((self.frame + frames as u64) as f64 + 1. - FRAME_EPSILON)
            };
            *end < after
        });
        let until = match turn {
            Some((end, _)) => end,
            None if self.stretch.tempo.constant().is_some() => next - FRAME_EPSILON * per_frame,
            None => self
                .stretch
                .at((self.frame + frames as u64) as f64 - FRAME_EPSILON),
        };

        let deadline = deadlines.of_block(rendered + frames);
        self.render_tracks(frames, until, (heard_at, rendered), deadline);
        self.render_clicks(frames, until);
        self.mix_tracks(frames, deadline);

        self.continuous_samples += frames as i64;
        if self.state == State::Stopped {
            self.waited += frames as u64;
        } else {
            self.frame += frames as u64;
            self.notes_from = until;
            if let Some((end, start)) = turn {
                if self.state == State::Playing {
                    self.leave_place(false, false);
                    self.run.pass = self.run.pass.saturating_add(1);
                    self.start_run();
                }
                self.state = State::Playing;
                let tempo = &self.plan.plan.tempo;
                let resume = if tempo.constant().is_some() {
                    start + (next - end)
                } else {
                    let early = self.stretch.frames(end) - self.frame as f64;
                    tempo.tick_at(
                        tempo.frames_at(start)
                            - early * moss_project_model::SAMPLE_RATE / self.sample_rate,
                    )
                };
                self.go_to(resume, start);
            }
        }
        frames
    }

    /// In front of a bounce and behind it the song stands still, but for plug-ins it goes on.
    fn goes_on(&self) -> bool {
        self.leads_in && self.state == State::Stopped
    }

    fn told_frame(&self) -> u64 {
        self.frame + if self.goes_on() { self.waited } else { 0 }
    }

    fn first_tick(&self) -> f64 {
        self.stretch
            .at(self.told_frame() as f64 + 1. - FRAME_EPSILON)
    }

    /// What plugins are told about the block.
    fn transport(&self) -> Transport {
        let goes_on = self.goes_on();
        let position = match self.state {
            // They are not meant to play yet, and some cannot count below zero.
            State::CountIn(start) => start as f64,
            // For the same reason it goes on from the start, and then jumps back. Behind the
            // song it goes on from the end.
            _ if goes_on => self.stretch.tick_at(self.told_frame()),
            _ => self.position(),
        };
        // The bar that begins within the first frame counts already, as it does
        // for notes and clicks. After a loop, the position can be that early.
        let per_frame = self.stretch.per_frame(position);
        let first = if goes_on || self.stretch.tempo.constant().is_some() {
            position + per_frame * (1.0 - FRAME_EPSILON)
        } else {
            self.first_tick()
        };
        let bar = self.plan.plan.bars.at(first as Ticks);
        let position = position.max(bar.start as f64);
        let beats = |ticks: f64| ticks / TICKS_PER_QUARTER as f64;
        Transport {
            playing: goes_on || self.state == State::Playing,
            bpm: self.stretch.tempo.bpm_at(first).get(),
            position_beats: beats(position),
            time_signature: (bar.signature.beats(), bar.signature.unit()),
            bar_start_beats: beats(bar.start as f64),
            bar: bar.index as i32,
            position_samples: match self.plan.plan.tempo.constant() {
                Some(_) => (position / per_frame).round() as i64,
                None => (self.plan.plan.tempo.frames_at(position) * self.sample_rate
                    / moss_project_model::SAMPLE_RATE)
                    .round() as i64,
            },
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
        if let Some(input) = &mut self.input {
            input.render(frames, self.sample_rate);
        }
        let transport = self.transport();
        let playing = self.state == State::Playing;
        let block = Block {
            transport: &transport,
            frames,
            deadline,
            stretch: &self.stretch,
            from: playing.then_some(self.frame),
            is_stopped: self.state == State::Stopped && !self.leads_in,
            fades: self.fades,
        };
        let live = (self.live).take(callback.0, self.sample_rate, callback.1, frames);
        let (stretch, frame) = (&self.stretch, self.frame as i64);
        let per_frame = stretch
            .tempo
            .constant()
            .map(|bpm| bpm.samples_per_tick(stretch.rate).recip());
        self.plan.timeline.push(
            self.frame,
            frames,
            playing,
            self.notes_from,
            |at| match self.state {
                State::Playing => stretch.tick_at(at).max(self.automation_from),
                State::CountIn(start) => start as f64,
                State::Stopped => stretch.tick_at(self.frame),
            },
            |at| {
                if at == self.frame + frames as u64 {
                    // This can be the loop edge inside the next frame.
                    until
                } else if let Some(per_frame) = per_frame {
                    stretch.origin + at as f64 * per_frame - FRAME_EPSILON * per_frame
                } else {
                    stretch.at(at as f64 - FRAME_EPSILON)
                }
            },
        );
        self.ready.clear();
        self.waiting.clear();
        for (i, track) in self.tracks.iter_mut().enumerate() {
            track.pending = self.inputs[i].count;
            if track.pending == 0 {
                self.ready.push(i);
            }
        }

        let mut patience = now().min(deadline);
        loop {
            while let Some(i) = self.ready.pop() {
                let (before, rest) = self.tracks.split_at_mut(i);
                let (track, after) = rest.split_first_mut().expect("ready track");
                let (plan, facts) = match track.place {
                    Some(p) => (&self.plan.plan.tracks[p], self.plan.facts[p]),
                    None => (&self.nothing, Facts::default()),
                };
                let mix = track.prepare_input(
                    plan,
                    facts,
                    &block,
                    self.input.as_deref(),
                    &self.plan.timeline,
                );
                self.inputs[i].mix(before, after, mix, &self.plan, &self.nothing, frames);
                let state = match track.place {
                    Some(p) => &mut self.plan.states[p],
                    None => &mut self.empty,
                };
                if let Some((from, delay)) = &mut state.pair_delay
                    && let Some((_, pair)) = plan.input
                    && let j = self.indices[*from]
                    && j != usize::MAX
                {
                    let source = if j < i { &before[j] } else { &after[j - i - 1] };
                    track.mix_pair(source, pair, delay, frames);
                }
                let window = playing.then_some(Window {
                    from: self.notes_from,
                    until,
                    offset_of: |tick| frame_in_block(stretch, tick, frame, frames) as u32,
                });
                let live = if track.is_leaving || !plan.is_instrument {
                    &[][..]
                } else {
                    track.performance.route(
                        track.key,
                        &self.destinations,
                        live,
                        &mut self.live_events,
                    )
                };
                let mut automation = Automation {
                    track: plan,
                    timeline: &self.plan.timeline,
                    state,
                    frames,
                };
                track.start(
                    &mut automation,
                    facts,
                    window,
                    live,
                    &mut self.scratch,
                    &block,
                );
                self.waiting.push(i);
            }

            if let Some(helpers) = &mut self.helpers {
                let (tracks, indices) = (&self.tracks, &self.indices);
                // One that leaves can be without a state of its own. It is left for below.
                let has_state = |i: usize| tracks[i].place.is_some_and(|place| indices[place] == i);
                let is_next = |&i: &usize| tracks[i].is_next_own() && has_state(i);
                self.wave.clear();
                self.wave
                    .extend(self.waiting.iter().copied().filter(is_next));
                // The dearest first. If one began last, all others would wait for it.
                self.wave
                    .sort_unstable_by_key(|i| Reverse(tracks[*i].cost()));
                let nanos = self.wave.iter().map(|i| u64::from(tracks[*i].cost()));
                let nanos = nanos.sum();
                let tracks = Items::new(&mut self.tracks);
                let states = Items::new(&mut self.plan.states);
                let (plan, timeline) = (&self.plan.plan, &self.plan.timeline);
                let renderer = thread::current().id();
                helpers.share(self.wave.len(), nanos, &|piece| {
                    // SAFETY: each track is in the wave once, and nobody else touches it.
                    let track = unsafe { &mut *tracks.at(self.wave[piece]) };
                    let place = track.place.expect("it has a state of its own");
                    let mut automation = Automation {
                        track: &plan.tracks[place],
                        timeline,
                        // SAFETY: only this track of the wave has this place.
                        state: unsafe { &mut *states.at(place) },
                        frames,
                    };
                    let is_helper = thread::current().id() != renderer;
                    track.play_own_timed(&block, &mut automation, is_helper);
                });
            }

            let mut n = 0;
            while n < self.waiting.len() {
                let i = self.waiting[n];
                let track = &mut self.tracks[i];
                let (plan, state) = match track.place {
                    Some(p) => (&self.plan.plan.tracks[p], &mut self.plan.states[p]),
                    None => (&self.nothing, &mut self.empty),
                };
                let mut automation = Automation {
                    track: plan,
                    timeline: &self.plan.timeline,
                    state,
                    frames,
                };
                if !track.go_on(&block, patience, &mut automation, self.helpers.is_some()) {
                    n += 1;
                    continue;
                }
                track.finish(&automation);
                self.waiting.swap_remove(n);
                if self.plan.graph.has_detectors
                    && let Some(place) = self.tracks[i].place
                {
                    for &(to, slot) in &self.plan.graph.nodes[place].detectors {
                        let j = self.indices[to];
                        if j == usize::MAX {
                            continue;
                        }
                        let (before, rest) = self.tracks.split_at_mut(i);
                        let (source, after) = rest.split_first_mut().expect("finished track");
                        let target = if j < i {
                            &mut before[j]
                        } else {
                            &mut after[j - i - 1]
                        };
                        if slot != 0 {
                            target.feed(slot, source, &self.plan, frames);
                        }
                        target.pending -= 1;
                        if target.pending == 0 {
                            self.ready.push(j);
                        }
                    }
                }
                for e in 0..self.tracks[i].routes.edges.len() {
                    let j = self.tracks[i].routes.edges[e].target;
                    if let Some(target) = self.tracks.get_mut(j) {
                        target.pending -= 1;
                        if target.pending == 0 {
                            self.ready.push(j);
                        }
                    }
                }
                if !self.ready.is_empty() {
                    break;
                }
            }
            let is_next = |i: &usize| self.tracks[*i].is_next_own();
            patience = if !self.ready.is_empty()
                || self.helpers.is_some() && self.waiting.iter().any(is_next)
            {
                now().min(deadline)
            } else {
                match self.waiting.len() {
                    0 => return,
                    1 => deadline,
                    _ => deadline.min(now() + PATIENCE),
                }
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
                Some((beat.start, beat.weight))
            }
            State::CountIn(start) => Some(next_count(bars, start, tick)),
            _ => None,
        };
        let mut done = 0;
        let mut from = self.notes_from;
        while let Some((tick, weight)) = next_beat(from)
            && (tick as f64) < until
        {
            let frame = frame_in_block(&self.stretch, tick, self.frame as i64, frames).max(done);
            (self.metronome).add_to(&mut left[done..frame], &mut right[done..frame]);
            self.metronome.strike(weight);
            done = frame;
            from = (tick + 1) as f64;
        }
        (self.metronome).add_to(&mut left[done..], &mut right[done..]);
        self.metronome_delay.process(self.latency, left, right);
    }

    fn mix_tracks(&mut self, frames: usize, deadline: Instant) {
        let preview_transport = self.preview.as_ref().map(|_| self.transport());
        for channel in &mut *self.mix {
            channel[..frames].fill(0.0);
        }
        for channel in &mut *self.monitored {
            channel[..frames].fill(0.);
        }
        self.inputs[self.tracks.len()].mix(
            &mut self.tracks,
            &mut [],
            (&mut self.mix, Some(&mut self.monitored)),
            &self.plan,
            &self.nothing,
            frames,
        );
        let [left, right] = &mut *self.mix;
        if let Some(input) = self.input.as_mut() {
            let [l, r] = &mut *self.monitored;
            let mut master = self.master;
            master.apply(&mut l[..frames], &mut r[..frames]);
            for i in 0..frames {
                if input
                    .guard
                    .check(l[i].abs().max(r[i].abs()), self.sample_rate)
                {
                    input
                        .status
                        .tripped
                        .store(true, std::sync::atomic::Ordering::Release);
                    input.guard = Default::default();
                    break;
                }
            }
        }
        if self.preview.is_some() || self.preview_tail != [0.; 2] {
            // Monitoring has already consumed this scratch buffer.
            let [l, r] = &mut *self.monitored;
            l[..frames].fill(0.);
            r[..frames].fill(0.);
            if let (Some(player), Some(transport)) = (&mut self.preview, preview_transport) {
                player.process(
                    &transport,
                    &[],
                    deadline,
                    &mut l[..frames],
                    &mut r[..frames],
                );
            }
            let decay = (1. - 1500. / self.sample_rate) as f32;
            for i in 0..frames {
                self.preview_last = [l[i] + self.preview_tail[0], r[i] + self.preview_tail[1]];
                left[i] += self.preview_last[0];
                right[i] += self.preview_last[1];
                self.preview_tail = self
                    .preview_tail
                    .map(|x| if x.abs() < 1e-12 { 0. } else { x * decay });
            }
        }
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

    pub fn has_pending_echo(&mut self) -> bool {
        self.tracks
            .iter_mut()
            .any(|track| track.processors().any(|p| p.has_pending_echo()))
    }

    /// Takes back all processors, for whoever may drop them.
    pub fn into_processors(self) -> Vec<Box<dyn AudioProcessor>> {
        (self.tracks.into_iter())
            .flat_map(|track| track.into_processors())
            .collect()
    }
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

/// The first beat at or after `from` while counting in to `start`. The beats are those of
/// the bar at `start`, continued backwards.
fn next_count(bars: &Bars, start: Ticks, from: f64) -> (Ticks, Weight) {
    let bar = bars.at(start);
    let length = bar.signature.beat_length();
    let beat = ((from - bar.start as f64) / length as f64).ceil() as Ticks;
    (bar.start + beat * length, bar.signature.weight(beat))
}

#[cfg(test)]
mod tests;
