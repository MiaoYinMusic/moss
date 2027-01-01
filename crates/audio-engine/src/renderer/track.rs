//! A track on the audio thread: its processors, fader and what it plays.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

use moss_project_model::Ticks;

use crate::engine::playback_plan::{Compiled, Facts, PlanClip, PlanTrack, TrackKey, same_clips};
use crate::processor::{
    AudioProcessor, MAX_BLOCK, MAX_EVENTS, MAX_LATENCY, NoteEvent, NoteKind, Transport, is_usable,
};
use crate::renderer::automation::{Automation, Knobs, Timeline};
use crate::renderer::clips::{Fades, Stretch, add_clips, add_started_clips, punch_out, skip_past};
use crate::renderer::midi_performance::{Performance, Scratch, Window};
use crate::renderer::mixer::{DelayLine, Fader, Tail};
use crate::renderer::note_path::{Listener, NotePath, Source};
use crate::renderer::routing::Routes;

/// The instrument and the effects after it.
pub const MAX_SLOTS: usize = 9;

/// How long switching an effect on or off takes.
const BYPASS_SECONDS: f64 = 0.005;

/// The peak levels of a track or of the output, on their way to the main thread.
///
/// They are the bits of non-negative `f32`s. Their order as integers matches
/// their order as floats, so `fetch_max` keeps the peak.
#[derive(Default)]
pub(crate) struct PeakMeter([AtomicU32; 2]);

impl PeakMeter {
    pub fn raise(&self, peaks: [f32; 2]) {
        for (level, peak) in self.0.iter().zip(peaks) {
            level.fetch_max(peak.to_bits(), Relaxed);
        }
    }

    pub fn take(&self) -> [f32; 2] {
        [0, 1].map(|channel| f32::from_bits(self.0[channel].swap(0, Relaxed)))
    }
}

/// What all tracks have in common during a block.
pub(crate) struct Block<'a> {
    pub transport: &'a Transport,
    pub frames: usize,
    pub deadline: Instant,
    pub stretch: &'a Stretch,
    /// The place of the block in `stretch`, if it is playing.
    pub from: Option<u64>,
    /// Nobody hears a clock: no count-in, and no silence before a bounce either.
    pub is_stopped: bool,
    pub fades: Fades,
}

#[derive(Default)]
struct Slot {
    processor: Option<Box<dyn AudioProcessor>>,
    bypassed: bool,
    /// How much of the processed sound is in the mix: 0 if bypassed, else 1, and
    /// shortly something in between.
    wet: f32,
    knobs: Knobs,
    latency: usize,
}

/// How the processor of a slot hears and sends notes.
#[derive(Default)]
struct NotePort {
    listener: Listener,
    /// Goes up when the notes that come from here begin anew.
    generation: u32,
    /// The effects behind it hear its own notes. See [`AudioProcessor::sends_notes`].
    has_sent: bool,
}

impl NotePort {
    /// The processor has forgotten the keys that it has sent.
    fn begin_anew(&mut self) {
        self.generation += 1;
        self.has_sent = false;
    }
}

#[derive(Default)]
struct Detector {
    source: Option<TrackKey>,
    fed: bool,
    last: [f32; 2],
    tail: [f32; 2],
    remaining: f32,
    gain: Option<f32>,
}

impl Detector {
    fn switch(&mut self, source: Option<TrackKey>, first: bool) {
        if self.source != source {
            self.source = source;
            self.tail = self.last;
            self.remaining = if first { 0. } else { 1. };
            self.gain = None;
        }
    }

    fn fade(&mut self, l: &mut f32, r: &mut f32, step: f32) {
        self.remaining = (self.remaining - step).max(0.);
        for (c, sample) in [l, r].into_iter().enumerate() {
            *sample += (self.tail[c] - *sample) * self.remaining;
            self.last[c] = *sample;
        }
    }
}

impl Slot {
    fn is_active(&self) -> bool {
        self.processor.is_some() && (!self.bypassed || self.wet > 0.0)
    }

    fn takes_notes(&self) -> bool {
        (self.processor.as_ref()).is_some_and(|processor| processor.takes_notes())
    }

    fn is_mixed(&self) -> bool {
        self.bypassed || self.wet < 1.0
    }
}

pub(crate) type Stereo = [[f32; MAX_BLOCK]; 2];

type Regions<'a> = (&'a [PlanClip], Option<(Ticks, Ticks)>);

/// One entry into a strip. Fade in project time, then wait for the sound
/// that passed through the processors in front of this entry.
struct ClipInput {
    pending: usize,
    delay: DelayLine,
    tail: Tail,
}

impl ClipInput {
    fn new(sample_rate: f64) -> Self {
        Self {
            pending: 0,
            delay: DelayLine::new(),
            tail: Tail::new(Fades::new(sample_rate).jump as usize),
        }
    }

    fn is_empty(&self) -> bool {
        self.pending == 0 && self.tail.is_empty()
    }

    /// Crossfades from some clips to others during the next moment. The new ones
    /// play by themselves; only the difference has to be added. A clip that would
    /// start at `frame` or later was never heard, so there is nothing to fade.
    fn fade_to(
        &mut self,
        scratch: &mut Stereo,
        old: Regions<'_>,
        new: Option<Regions<'_>>,
        stretch: &Stretch,
        frame: u64,
        fades: Fades,
    ) {
        let jump = new.is_none().then_some(frame);
        let new = new.unwrap_or_default();
        if old.0.is_empty() && new.0.is_empty() {
            return;
        }
        let [left, right] = scratch;
        self.tail.restart();
        let mut done = 0;
        while done < self.tail.frames() {
            let frames = (self.tail.frames() - done).min(MAX_BLOCK);
            let from = frame + done as u64;
            for ((clips, punch), sign) in [(old, 1.0), (new, -1.0)] {
                let (left, right) = (&mut left[..frames], &mut right[..frames]);
                left.fill(0.0);
                right.fill(0.0);
                add_started_clips(clips, stretch, frame as i64, from, fades, left, right);
                if let Some(range) = punch {
                    punch_out(range, stretch, from, fades.cut, jump, left, right);
                }
                self.tail.add(done, sign, left, right);
            }
            done += frames;
        }
    }

    fn render(
        &mut self,
        (clips, punch): Regions<'_>,
        longest: Ticks,
        margin: i64,
        block: &Block,
        delay: usize,
        buffer: &mut Stereo,
    ) {
        let frames = block.frames;
        let [left, right] = buffer;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        left.fill(0.0);
        right.fill(0.0);
        let has_clips = !clips.is_empty() || !self.tail.is_empty();
        if has_clips {
            if let Some(from) = block.from {
                let (stretch, fades) = (
                    block.stretch,
                    Fades {
                        margin,
                        ..block.fades
                    },
                );
                let clips = skip_past(clips, longest, stretch, from, fades);
                add_clips(clips, stretch, from, fades, left, right);
                if let Some(range) = punch {
                    punch_out(range, stretch, from, fades.cut, None, left, right);
                }
            }
            self.tail.add_to(left, right);
        }
        if has_clips || self.pending > 0 {
            self.pending = if has_clips {
                delay
            } else {
                self.pending.saturating_sub(frames)
            };
            self.delay.process(delay, left, right);
        }
    }
}

pub(crate) struct PrintInput {
    before: usize,
    longest: Ticks,
    previous_longest: Ticks,
    input: ClipInput,
}

impl PrintInput {
    pub fn prepare(track: &PlanTrack, sample_rate: f64) -> Vec<Self> {
        if track.prints.is_empty() {
            return Vec::new();
        }
        // Leave room for the places that were in the previous plan and
        // still have a fade or delayed audio to play.
        let mut inputs = Vec::with_capacity(MAX_SLOTS);
        for group in &track.prints {
            inputs.push(Self {
                before: group.before,
                previous_longest: 0,
                longest: group
                    .clips
                    .iter()
                    .map(|c| c.end.saturating_sub(c.start))
                    .max()
                    .unwrap_or(0),
                input: ClipInput::new(sample_rate),
            });
        }
        inputs
    }

    fn clips<'a>(&self, track: &'a PlanTrack) -> Option<&'a Arc<[PlanClip]>> {
        track
            .prints
            .iter()
            .find(|p| p.before == self.before)
            .map(|p| &p.clips)
    }

    fn follow(current: &mut Vec<Self>, fresh: &mut Vec<Self>, previous: &PlanTrack) {
        if fresh.is_empty() {
            if !current.is_empty()
                && previous.prints.is_empty()
                && current.iter().all(|p| p.input.is_empty())
            {
                std::mem::swap(current, fresh);
            }
            return;
        }
        // Unused buffers go back with the plan, never freed here.
        for i in (0..current.len()).rev() {
            let old = &mut current[i];
            // Once an entry has drained, its history is stale. A longer
            // latency on reuse could otherwise bring back the old sound.
            if old.input.is_empty() && old.clips(previous).is_none() {
                continue;
            }
            match fresh.binary_search_by_key(&old.before, |p| p.before) {
                Ok(j) => {
                    fresh[j].previous_longest = old.longest;
                    std::mem::swap(&mut fresh[j].input, &mut old.input);
                }
                // One entry per place, so the reserved capacity is enough.
                Err(j) => fresh.insert(j, current.remove(i)),
            }
        }
        std::mem::swap(current, fresh);
    }
}

pub(crate) struct Track {
    pub key: TrackKey,
    /// Where the track is in the current plan. It is silent without a place.
    pub place: Option<usize>,
    pub performance: Performance,
    pub monitor: crate::devices::monitor::Switch,
    monitoring_block: bool,
    pub carries_input: bool,
    /// The wait for slower tracks is in front of this one, because an input comes
    /// or came through here.
    pub waits_first: bool,
    /// How much of the wait has come from behind it in this callback.
    pub moved: usize,
    monitored: Box<Stereo>,
    before_inserts: Option<[f32; 2]>,
    clip_gain: [f32; MAX_BLOCK],
    /// It was removed, and is fading out.
    pub is_leaving: bool,
    /// The latency of all processors together, as of this callback.
    pub latency: usize,
    meter: Arc<PeakMeter>,
    /// What the windows of the MIDI effects show.
    pub midi_lights: Arc<moss_project_model::MidiLights>,
    slots: [Slot; MAX_SLOTS],
    // Keep the hot loop over slots compact, including on strips without inserts.
    detectors: [Detector; MAX_SLOTS],
    note_ports: [NotePort; MAX_SLOTS],
    /// Whether slot 0 is in use.
    is_instrument: bool,

    /// The slot that has the block now, and whether it was begun already.
    stage: usize,
    has_begun: bool,
    signal: Box<Stereo>,
    notes: NotePath,
    /// Whether an effect wants them.
    has_listener: bool,
    /// The notes and parameters of the current effect.
    events: Vec<NoteEvent>,
    /// The signal before an effect that is fading in or out.
    dry: Box<Stereo>,

    /// Audio clips that join the signal after the instrument.
    clips: Box<Stereo>,
    input: ClipInput,
    prints: Vec<PrintInput>,
    next_print: usize,

    mix_delay: DelayLine,
    pub detector_delay: Option<DelayLine>,
    pub routes: Routes,
    residual: Fader,
    meter_on_output: bool,
    pub arrival: usize,
    pub pending: usize,
    slot_time: usize,
    pub needs_history: bool,
    peaks: [f32; 2],
    bypass_step: f32,
    /// Nothing was rendered yet, so nothing can click.
    is_unheard: bool,
    /// How many nanoseconds our own devices take on the thread that renders, from this slot up to
    /// the next plug-in. Only for the threads that share the work of a file, never for the sound.
    pub costs: [u32; MAX_SLOTS],
}

/// How many nanoseconds a stretch takes on the thread that renders, after it has just taken `took`.
/// On a slow core a helper needs up to four times as long. If that counted, the same work would wake
/// more and more helpers.
pub fn cost_for_renderer(before: u32, took: u32, is_helper: bool) -> u32 {
    match is_helper {
        true => before.clamp(took / 4, took),
        false => took,
    }
}

impl Track {
    pub fn new(key: TrackKey, sample_rate: f64, meter: Arc<PeakMeter>) -> Box<Self> {
        let silence = || Box::new([[0.0; MAX_BLOCK]; 2]);
        Box::new(Self {
            key,
            place: None,
            performance: Performance::new(),
            monitor: Default::default(),
            monitoring_block: false,
            carries_input: false,
            waits_first: false,
            moved: 0,
            monitored: silence(),
            before_inserts: None,
            clip_gain: [1.; MAX_BLOCK],
            is_leaving: false,
            latency: 0,
            meter,
            midi_lights: Arc::default(),
            slots: Default::default(),
            detectors: Default::default(),
            note_ports: Default::default(),
            is_instrument: false,
            stage: 0,
            has_begun: false,
            signal: silence(),
            notes: NotePath::new(),
            has_listener: false,
            events: Vec::with_capacity(MAX_EVENTS),
            dry: silence(),
            clips: silence(),
            input: ClipInput::new(sample_rate),
            prints: Vec::new(),
            next_print: 0,
            mix_delay: DelayLine::new(),
            detector_delay: None,
            routes: Routes::new(sample_rate),
            residual: Fader::new(sample_rate),
            meter_on_output: false,
            arrival: 0,
            pending: 0,
            slot_time: 0,
            needs_history: false,
            peaks: [0.0; 2],
            bypass_step: (1.0 / (BYPASS_SECONDS * sample_rate)) as f32,
            is_unheard: true,
            costs: [0; MAX_SLOTS],
        })
    }

    pub fn processors(&mut self) -> impl Iterator<Item = &mut Box<dyn AudioProcessor>> {
        (self.slots.iter_mut()).filter_map(|slot| slot.processor.as_mut())
    }

    pub fn into_processors(self) -> impl Iterator<Item = Box<dyn AudioProcessor>> {
        self.slots.into_iter().filter_map(|slot| slot.processor)
    }

    /// Puts a processor into a slot and returns the one that was there, or the new
    /// one if there is no such slot.
    pub fn insert(
        &mut self,
        slot: usize,
        processor: Option<Box<dyn AudioProcessor>>,
    ) -> Option<Box<dyn AudioProcessor>> {
        let Some(place) = self.slots.get_mut(slot) else {
            return processor;
        };
        if let Some(old) = &mut place.processor {
            // It may come back in another slot, and will not see the ends of its notes.
            old.silence();
        }
        if slot == 0 {
            self.performance.forget();
        }
        place.knobs.forget();
        self.note_ports[slot] = NotePort {
            generation: self.note_ports[slot].generation + 1,
            ..NotePort::default()
        };
        self.detectors[slot] = Detector::default();
        // An effect fades in.
        let at_once = slot == 0 || self.is_unheard;
        place.wet = if at_once && !place.bypassed { 1.0 } else { 0.0 };
        std::mem::replace(&mut place.processor, processor)
    }

    pub fn send_curves_again(&mut self, slot: usize) {
        if let Some(place) = self.slots.get_mut(slot) {
            place.knobs.forget();
        }
    }

    pub fn set_bypass(&mut self, slot: usize, bypassed: bool) {
        let Some(place) = self.slots.get_mut(slot) else {
            return;
        };
        if !bypassed && place.wet == 0.0 {
            // It was told nothing meanwhile.
            if slot == 0 {
                self.performance.forget();
            }
            self.note_ports[slot].begin_anew();
        }
        place.bypassed = bypassed;
    }

    /// Takes over what the plan says about this track.
    pub fn follow(&mut self, previous: &PlanTrack, plan: &mut Compiled, from: f64) {
        use crate::renderer::midi_performance::{ScoreChange, score_change};

        self.routes
            .follow(previous, plan, self.place, self.is_unheard);
        if let Some(i) = self.place {
            let track = &plan.plan.tracks[i];
            PrintInput::follow(&mut self.prints, &mut plan.states[i].prints, previous);
            self.is_instrument = track.is_instrument;
            let change = score_change(track, previous);
            if !matches!(change, ScoreChange::Replace) {
                self.performance.follow_takes(previous, track, from);
            }
            self.performance.change_score(change);
            let notes_by_key = &plan.states[i].notes_by_key;
            self.performance.follow(track, notes_by_key, from);
        }
    }

    pub fn measure_latency(&mut self, frames: usize) {
        self.arrival = 0;
        self.latency = 0;
        self.needs_history = false;
        self.has_listener = false;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some(processor) = &mut slot.processor {
                processor.begin_callback(frames);
            }
            slot.latency = match &slot.processor {
                Some(p) if (i != 0 || self.is_instrument) && slot.is_active() => {
                    p.latency() as usize
                }
                _ => 0,
            };
            self.latency = (self.latency + slot.latency).min(MAX_LATENCY);
            self.has_listener |= i != 0 && slot.is_active() && slot.takes_notes();
        }
    }

    pub fn read_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.);
        r.fill(0.);
        if self.is_instrument
            && self.slots[0].is_active()
            && let Some(p) = &self.slots[0].processor
        {
            p.output_pair(pair, l, r);
        }
    }

    pub fn mix_pair(
        &mut self,
        source: &Track,
        pair: u8,
        delay: &mut crate::renderer::mixer::DelayLine,
        frames: usize,
    ) {
        let lag = self.input_time().saturating_sub(source.before_slot(1));
        let [l, r] = &mut *self.dry;
        let (l, r) = (&mut l[..frames], &mut r[..frames]);
        source.read_pair(pair, l, r);
        delay.process(lag, l, r);
        let mix = if self.is_instrument {
            &mut self.clips
        } else {
            &mut self.signal
        };
        for (dest, samples) in mix.iter_mut().zip([l, r]) {
            for (sum, x) in dest.iter_mut().zip(samples) {
                *sum += *x;
            }
        }
    }

    pub fn before_slot(&self, slot: usize) -> usize {
        self.slots[..slot]
            .iter()
            .map(|s| s.latency)
            .sum::<usize>()
            .min(MAX_LATENCY)
    }

    /// Each detector has its own playback time, including every insert
    /// before its slot.
    pub fn feed(&mut self, slot: usize, source: &Track, plan: &Compiled, frames: usize) {
        let at = (self.arrival + self.before_slot(slot)).min(MAX_LATENCY);
        let delay = at.saturating_sub(source.latency);
        let detector = &mut self.detectors[slot];
        let slot = &mut self.slots[slot];
        if !slot.is_active() {
            return;
        }
        let (Some(place), Some(processor)) = (source.place, &mut slot.processor) else {
            return;
        };
        let track = &plan.plan.tracks[place];
        detector.switch(Some(source.key), self.is_unheard);
        detector.fed = true;
        let [l, r] = &mut *self.dry;
        let (l, r) = (&mut l[..frames], &mut r[..frames]);
        // The history need not have this block if nothing has to wait.
        l.copy_from_slice(&source.signal[0][..frames]);
        r.copy_from_slice(&source.signal[1][..frames]);
        source
            .mix_delay
            .tap(delay, delay, l, r, source.detector_delay.as_ref());
        for i in 0..frames {
            let muted = track.muted_at(plan.timeline.at(at, i).tick);
            let target = if muted { 0. } else { 1. };
            let gain = detector.gain.get_or_insert(target);
            let step = self.bypass_step * 1.25;
            *gain += (target - *gain).clamp(-step, step);
            l[i] *= *gain;
            r[i] *= *gain;
            detector.fade(&mut l[i], &mut r[i], self.bypass_step);
        }
        processor.side_chain(l, r);
    }

    pub fn input_time(&self) -> usize {
        (self.arrival + self.slots[0].latency).min(MAX_LATENCY)
    }

    /// Playback has stopped or jumped. The instrument lets go of what the plan
    /// holds, and with `stop_live` of everything.
    pub fn let_go(&mut self, stop_live: bool, tail: bool) {
        self.performance.release_plan();
        self.performance.chase();
        if stop_live {
            self.performance.release_live();
        }
        if !tail && !self.carries_input && (stop_live || !self.performance.is_played_live()) {
            self.processors().for_each(|processor| processor.reset());
            self.performance.processors_reset();
            self.hear_the_track();
        }
    }

    /// Playback starts. What was sent before, perhaps by a click on a key in a window,
    /// must not make it another one than an export.
    pub fn begin_to_play(&mut self) {
        if !self.performance.is_played_live() {
            self.hear_the_track();
        }
    }

    /// Until a processor sends a note, the effects behind it hear those before it.
    fn hear_the_track(&mut self) {
        (self.note_ports.iter_mut()).for_each(|port| port.has_sent = false);
    }

    /// The track is no longer in the plan. It fades out, and then it can go.
    pub fn leave(&mut self) {
        self.performance.release_live();
        self.is_leaving = true;
        self.routes.leave();
    }

    pub fn has_faded_out(&self) -> bool {
        self.routes.edges.iter().all(|e| e.level.is_silent())
    }

    /// Between blocks the signal buffer is free for rendering the fades.
    pub fn fade_to(
        &mut self,
        old: &PlanTrack,
        new: Option<&PlanTrack>,
        stretch: &Stretch,
        frame: u64,
        fades: Fades,
    ) {
        let same_punch = new.is_some_and(|track| track.punch == old.punch);
        if !same_punch || new.is_none_or(|new| !same_clips(&old.clips, &new.clips)) {
            self.input.fade_to(
                &mut self.signal,
                (&old.clips, old.punch),
                new.map(|track| (track.clips.as_ref(), track.punch)),
                stretch,
                frame,
                fades,
            );
        }
        for print in &mut self.prints {
            let previous = print.clips(old);
            let next = new.and_then(|track| print.clips(track));
            if let (Some(a), Some(b)) = (previous, next)
                && same_punch
                && Arc::ptr_eq(a, b)
            {
                continue;
            }
            let longest = print.longest.max(print.previous_longest);
            let [from, to] = [previous, next].map(|group| {
                let clips = group.map_or(&[][..], |clips| clips);
                skip_past(clips, longest, stretch, frame, fades)
            });
            print.input.fade_to(
                &mut self.signal,
                (from, old.punch),
                new.map(|track| (to, track.punch)),
                stretch,
                frame,
                fades,
            );
        }
    }

    /// Own clips wait for the latest input. On instrument tracks the
    /// incoming edges also wait for slot zero before joining the signal.
    pub fn prepare_input(
        &mut self,
        track: &PlanTrack,
        facts: Facts,
        block: &Block,
        input: Option<&crate::devices::monitor::Reader>,
        timeline: &Timeline,
    ) -> (&mut Stereo, Option<&mut Stereo>) {
        let delay = self.input_time();
        let clips = if self.is_instrument {
            &mut self.clips
        } else {
            &mut self.signal
        };
        self.input.render(
            (&track.clips, track.punch),
            facts.longest_clip,
            facts.cross_margin,
            block,
            delay,
            clips,
        );
        if self.carries_input {
            for channel in &mut *self.monitored {
                channel[..block.frames].fill(0.);
            }
        }
        // The monitor can finish fading within this block.
        self.monitoring_block = self.monitor.active();
        if self.monitoring_block {
            let punch = track.punch.filter(|_| {
                block.from.is_some() && self.monitor.selection.is_some_and(|s| s.stopped_only)
            });
            if punch.is_some() && block.from == Some(0) {
                self.monitor.release_regions();
            }
            self.monitor.mix(
                input,
                clips,
                &mut self.monitored,
                &mut self.clip_gain[..block.frames],
                self.bypass_step,
                punch.map(|(left, right)| {
                    move |i| (left as f64..right as f64).contains(&timeline.input_tick(delay, i))
                }),
            );
        } else if !self.prints.is_empty() {
            self.clip_gain[..block.frames].fill(1.);
        }
        (clips, self.carries_input.then_some(&mut *self.monitored))
    }

    pub fn start(
        &mut self,
        automation: &mut Automation,
        facts: Facts,
        window: Option<Window<impl Fn(Ticks) -> u32>>,
        live: &[NoteEvent],
        scratch: &mut Scratch,
        block: &Block,
    ) {
        self.is_unheard = false;
        if self.carries_input {
            // If this strip only hears the microphone, we know its exact
            // contribution even after a compressor or a stereo effect.
            let shared =
                (0..2).any(|i| self.signal[i][..block.frames] != self.monitored[i][..block.frames]);
            self.before_inserts = shared.then(|| peaks(&self.signal, block.frames));
        }
        let extra = std::mem::take(&mut automation.state.residual);
        if extra != [0.0; 2] {
            let now = self.residual.value();
            self.residual.jump([0, 1].map(|i| now[i] + extra[i]));
            self.residual.glide([0.0; 2]);
        }
        let frames = block.frames;
        if !self.residual.is_silent() {
            let [l, r] = if self.is_instrument {
                &mut *self.clips
            } else {
                &mut *self.signal
            };
            self.residual
                .add_to([1.0; 2], &mut l[..frames], &mut r[..frames]);
        }
        if self.is_instrument {
            if let (Some(score), Some(player)) =
                (&automation.track.midi_fx, &mut automation.state.midi)
            {
                self.performance.prepare_midi(
                    (automation.track, facts.controls_used),
                    window,
                    live,
                    scratch,
                    block,
                    (score, player, &self.midi_lights),
                );
            } else {
                self.performance.prepare(
                    automation.track,
                    facts.controls_used,
                    &automation.state.notes_by_key,
                    window,
                    live,
                    scratch,
                );
            }
            self.signal[0][..frames].fill(0.0);
            self.signal[1][..frames].fill(0.0);
        }

        self.notes.begin(block.transport.continuous_samples);
        // Without an instrument, only a print has notes here. Then its sound is in a
        // clip, and nobody plays live.
        let has_notes = self.slots[0].processor.is_some() || !automation.track.notes.is_empty();
        if self.has_listener && self.is_instrument && has_notes {
            let source = Source {
                slot: None,
                generation: self.note_ports[0].generation,
            };
            self.notes.send(source, 0, self.performance.events());
        }
        self.slot_time = if self.is_instrument { 0 } else { self.arrival };
        self.next_print = 0;
        self.stage = usize::from(!self.is_instrument);
        self.has_begun = false;
        self.skip_empty_slots(automation);
        self.begin(block, automation);
    }

    fn mix_prints(&mut self, track: &PlanTrack, block: &Block) {
        // Empty slots add no latency. All entries passed on the way to
        // the next processor (or the end of the strip) can join here.
        while let Some(print) = self.prints.get_mut(self.next_print)
            && print.before <= self.stage
        {
            self.next_print += 1;
            let clips = print.clips(track).map_or(&[][..], |clips| clips);
            if clips.is_empty() && print.input.is_empty() {
                continue;
            }
            print.input.render(
                (clips, track.punch),
                print.longest,
                0,
                block,
                self.slot_time,
                &mut self.clips,
            );
            for channel in &mut *self.clips {
                for (sample, gain) in channel[..block.frames]
                    .iter_mut()
                    .zip(self.clip_gain.iter())
                {
                    *sample *= gain;
                }
            }
            self.add_clips(block.frames);
        }
    }

    /// Lets the processor of the current slot begin, if it can.
    fn begin(&mut self, block: &Block, automation: &mut Automation) {
        if self.next_print < self.prints.len() {
            self.mix_prints(automation.track, block);
        }
        let Some(slot) = self.slots.get_mut(self.stage) else {
            return;
        };
        let [left, right] = &mut *self.signal;
        let (left, right) = (&mut left[..block.frames], &mut right[..block.frames]);
        if slot.is_mixed() {
            self.dry[0][..block.frames].copy_from_slice(left);
            self.dry[1][..block.frames].copy_from_slice(right);
        }
        let events = if self.stage == 0 {
            &mut self.performance.events
        } else {
            self.events.clear();
            let (time, frames) = (self.slot_time, block.frames);
            let listener = &mut self.note_ports[self.stage].listener;
            if slot.takes_notes()
                && (self.notes).hear(listener, time, frames, &mut self.events)
                && let Some(processor) = &mut slot.processor
            {
                processor.reset();
            }
            &mut self.events
        };
        (slot.knobs).add(self.stage, self.slot_time, automation, events);
        let notes = &events[..];
        if let Some(processor) = &mut slot.processor {
            let detector = &mut self.detectors[self.stage];
            if !std::mem::take(&mut detector.fed) && self.stage != 0 {
                detector.switch(None, false);
                if detector.remaining > 0. {
                    let [l, r] = &mut *self.clips;
                    for i in 0..block.frames {
                        l[i] = left[i];
                        r[i] = right[i];
                        detector.fade(&mut l[i], &mut r[i], self.bypass_step);
                    }
                    processor.side_chain(&l[..block.frames], &r[..block.frames]);
                } else {
                    detector.last = [left[block.frames - 1], right[block.frames - 1]];
                }
            }
            processor.sound_is_late(self.slot_time);
            self.has_begun = processor.begin(block.transport, notes, block.deadline, left, right);
        }
    }

    /// Whether one of our own devices is next, so that nobody has to wait for it.
    pub fn is_next_own(&self) -> bool {
        self.stage < MAX_SLOTS && !self.has_begun
    }

    /// Plays our own devices, as far as the next processor that works elsewhere, and lets that
    /// one begin. This touches nothing but the track and its state.
    pub fn play_own(&mut self, block: &Block, automation: &mut Automation) {
        while self.is_next_own() {
            if let Some(processor) = &mut self.slots[self.stage].processor {
                let notes = match self.stage {
                    0 => self.performance.events(),
                    _ => &self.events,
                };
                let [left, right] = &mut *self.signal;
                let (left, right) = (&mut left[..block.frames], &mut right[..block.frames]);
                processor.process(block.transport, notes, block.deadline, left, right);
            }
            self.leave_slot(automation);
            self.begin(block, automation);
        }
    }

    /// How many nanoseconds [`play_own`](Self::play_own) probably takes now.
    pub fn cost(&self) -> u32 {
        self.costs[self.stage]
    }

    /// Plays our own devices, and takes the time for the next [`cost`](Self::cost).
    pub fn play_own_timed(&mut self, block: &Block, automation: &mut Automation, is_helper: bool) {
        let (first, began) = (self.stage, Instant::now());
        self.play_own(block, automation);
        let took = began.elapsed().as_nanos() as u32;
        self.costs[first] = cost_for_renderer(self.costs[first], took, is_helper);
    }

    /// Goes on with the block, and waits for processors until `until` at most.
    /// Returns whether it is done.
    ///
    /// With helpers it also returns when one of our own devices follows on a plug-in, because
    /// they can play that one.
    pub fn go_on(
        &mut self,
        block: &Block,
        until: Instant,
        automation: &mut Automation,
        has_helpers: bool,
    ) -> bool {
        self.play_own(block, automation);
        while let Some(slot) = self.slots.get_mut(self.stage) {
            let [left, right] = &mut *self.signal;
            let (left, right) = (&mut left[..block.frames], &mut right[..block.frames]);
            if let Some(processor) = &mut slot.processor
                && !processor.finish(until, left, right)
            {
                if super::now() < block.deadline {
                    return false;
                }
                left.fill(0.0);
                right.fill(0.0);
            }
            self.leave_slot(automation);
            self.begin(block, automation);
            if has_helpers && self.is_next_own() {
                return false;
            }
            self.play_own(block, automation);
        }
        true
    }

    /// The processor of the current slot is done.
    fn leave_slot(&mut self, automation: &mut Automation) {
        let frames = automation.frames;
        self.has_begun = false;
        self.send_notes();
        let slot = &mut self.slots[self.stage];
        let [left, right] = &mut *self.signal;
        for sample in left[..frames].iter_mut().chain(&mut right[..frames]) {
            if !is_usable(*sample) {
                *sample = 0.0;
            }
        }
        if slot.is_mixed() {
            let target = if slot.bypassed { 0.0 } else { 1.0 };
            let step = if slot.bypassed { -1.0 } else { 1.0 } * self.bypass_step;
            for i in 0..frames {
                slot.wet = (slot.wet + step).clamp(0.0, 1.0);
                for (channel, dry) in [&mut *left, &mut *right].into_iter().zip(&*self.dry) {
                    channel[i] = dry[i] + (channel[i] - dry[i]) * slot.wet;
                }
            }
            if slot.wet == target
                && slot.bypassed
                && let Some(processor) = &mut slot.processor
            {
                // It will not see the ends of its notes.
                processor.silence();
                self.note_ports[self.stage].listener = Listener::default();
            }
        }
        self.advance(automation);
        self.stage += 1;
        self.skip_empty_slots(automation);
    }

    /// The effects behind the current slot hear the notes that it has sent, once it
    /// sends any.
    fn send_notes(&mut self) {
        let slot = &self.slots[self.stage];
        let Some(processor) = slot.processor.as_ref().filter(|p| p.sends_notes()) else {
            return;
        };
        let sent = processor.sent_notes();
        let port = &mut self.note_ports[self.stage];
        port.has_sent |= processor.only_makes_notes()
            || (sent.iter()).any(|event| matches!(event.kind, NoteKind::On { .. }));
        if self.has_listener && port.has_sent {
            let source = Source {
                slot: Some(self.stage as u8),
                generation: port.generation,
            };
            // As its sound is, before an instrument waits for other inputs.
            let time = (self.slot_time + slot.latency).min(MAX_LATENCY);
            self.notes.send(source, time, sent);
        }
    }

    fn skip_empty_slots(&mut self, automation: &mut Automation) {
        while let Some(slot) = self.slots.get(self.stage)
            && !slot.is_active()
        {
            self.advance(automation);
            self.stage += 1;
        }
    }

    fn advance(&mut self, automation: &mut Automation) {
        if self.stage != 0 {
            self.slot_time = (self.slot_time + self.slots[self.stage].latency).min(MAX_LATENCY);
            return;
        }
        let frames = automation.frames;
        self.slot_time = self.input_time();
        if let Some(delay) = &mut automation.state.instrument_delay {
            let [l, r] = &mut *self.signal;
            delay.process(self.arrival, &mut l[..frames], &mut r[..frames]);
        }
        self.add_clips(frames);
    }

    fn add_clips(&mut self, frames: usize) {
        for (signal, clips) in self.signal.iter_mut().zip(&*self.clips) {
            for (sample, clip) in signal[..frames].iter_mut().zip(clips) {
                *sample += *clip;
            }
        }
    }

    pub fn finish(&mut self, automation: &Automation) {
        let n = automation.frames;
        if let Some(delay) = &mut self.detector_delay {
            delay.store(
                self.needs_history,
                &self.signal[0][..n],
                &self.signal[1][..n],
            );
        }
        if self.carries_input {
            if self.before_inserts.is_none() {
                for (out, signal) in self.monitored.iter_mut().zip(&*self.signal) {
                    out[..n].copy_from_slice(&signal[..n]);
                }
            } else if let Some(before) = self.before_inserts
                && self.slots.iter().any(Slot::is_active)
            {
                // A shared nonlinear insert cannot be run twice. Estimate
                // its gain from the block, keeping playback out of the guard.
                let after = peaks(&self.signal, n);
                for (i, channel) in self.monitored.iter_mut().enumerate() {
                    let gain = after[i] / before[i].max(1e-8);
                    for sample in &mut channel[..n] {
                        *sample *= gain;
                    }
                }
            }
        }
        let kept = if self.needs_history && self.monitoring_block {
            // The input has been heard by the time that this comes back, so only
            // the regions are kept. After inserts the two are one sound.
            let is_clean = !self.slots.iter().any(Slot::is_active);
            let rising = self.clip_gain[..n].iter();
            for (side, kept) in self.dry.iter_mut().enumerate() {
                let sound = self.signal[side].iter().zip(&self.monitored[side]);
                for ((kept, (all, input)), gain) in kept.iter_mut().zip(sound).zip(rising.clone()) {
                    *kept = if is_clean { all - input } else { all * gain };
                }
            }
            &self.dry
        } else {
            &self.signal
        };
        self.mix_delay
            .store(self.needs_history, &kept[0][..n], &kept[1][..n]);
        // Reuse the output samples when they are exactly what the strip
        // meter needs. Rerouting and compensation must not move the meter.
        self.meter_on_output = !automation.track.output_is_off
            && self.routes.edges.iter().any(|r| {
                r.send.is_none()
                    && !r.fading
                    && r.delay == 0
                    && r.old_delay.unwrap_or(0) == 0
                    && r.level == self.routes.meter
            });
        if !self.meter_on_output {
            let [left, right] = &mut *self.dry;
            left[..n].copy_from_slice(&self.signal[0][..n]);
            right[..n].copy_from_slice(&self.signal[1][..n]);
            self.routes.meter.apply(
                automation.track,
                None,
                automation.timeline,
                self.latency,
                &mut left[..n],
                &mut right[..n],
            );
            for (peak, channel) in self.peaks.iter_mut().zip(&*self.dry) {
                for sample in &channel[..n] {
                    *peak = peak.max(sample.abs());
                }
            }
        }
    }

    pub fn mix_into(
        &mut self,
        edge: usize,
        track: &PlanTrack,
        timeline: &Timeline,
        (mix, monitored): (&mut Stereo, Option<&mut Stereo>),
        frames: usize,
    ) {
        let single = self.routes.edges.len() == 1;
        let route = &mut self.routes.edges[edge];
        if route.held {
            let [left, right] = mix;
            route
                .level
                .fade_last(route.last, &mut left[..frames], &mut right[..frames]);
            return;
        }
        let old = route.old_delay.replace(route.delay).unwrap_or(route.delay);
        let delayed = old != 0 || route.delay != 0;
        if self.carries_input
            && let Some(dest) = monitored
        {
            let [left, right] = &mut *self.dry;
            left[..frames].copy_from_slice(&self.monitored[0][..frames]);
            right[..frames].copy_from_slice(&self.monitored[1][..frames]);
            let mut level = route.level;
            level.apply(
                track,
                route.send,
                timeline,
                self.latency + route.delay,
                &mut left[..frames],
                &mut right[..frames],
            );
            for (channel, source) in dest.iter_mut().zip(&*self.dry) {
                for (sum, sample) in channel[..frames].iter_mut().zip(source) {
                    *sum += sample;
                }
            }
        }
        let buffer = if single {
            &mut self.signal
        } else {
            if old == 0 || route.delay == 0 {
                for (dry, signal) in self.dry.iter_mut().zip(&*self.signal) {
                    dry[..frames].copy_from_slice(&signal[..frames]);
                }
            }
            &mut self.dry
        };
        let [left, right] = &mut **buffer;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        if delayed {
            self.mix_delay.tap(route.delay, old, left, right, None);
        }
        route.last = [left[frames - 1], right[frames - 1]];
        route.level.apply(
            track,
            route.send,
            timeline,
            self.latency + route.delay,
            left,
            right,
        );
        let meter = self.meter_on_output && route.send.is_none() && !route.fading;
        if meter {
            self.routes.meter = route.level;
        }
        for ((channel, mix), peak) in [left, right].into_iter().zip(mix).zip(&mut self.peaks) {
            if meter {
                for (sample, mix) in channel.iter().zip(mix) {
                    *mix += sample;
                    *peak = peak.max(sample.abs());
                }
            } else {
                for (sample, mix) in channel.iter().zip(mix) {
                    *mix += sample;
                }
            }
        }
    }

    /// Tells the meter about the callback that is ending.
    pub fn publish_peaks(&mut self) {
        self.meter.raise(std::mem::take(&mut self.peaks));
    }
}

fn peaks(signal: &Stereo, frames: usize) -> [f32; 2] {
    [0, 1].map(|i| signal[i][..frames].iter().fold(0f32, |p, s| p.max(s.abs())))
}

#[cfg(test)]
impl Track {
    pub fn last_sample(&self) -> f32 {
        self.signal[0][0]
    }
}
