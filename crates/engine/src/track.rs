//! A track on the audio thread: its processors, fader and what it plays.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

use moss_model::Ticks;

use crate::clips::{Fades, Stretch, add_clips, add_started_clips, skip_past};
use crate::mixer::{DelayLine, Fader, Tail, pan_gains};
use crate::performance::{Performance, Window};
use crate::plan::{Facts, PlanClip, PlanTrack, TrackKey};
use crate::processor::{AudioProcessor, MAX_BLOCK, NoteEvent, Transport};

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
    pub fades: Fades,
}

#[derive(Default)]
struct Slot {
    processor: Option<Box<dyn AudioProcessor>>,
    bypassed: bool,
    /// How much of the processed sound is in the mix: 0 if bypassed, else 1, and
    /// shortly something in between.
    wet: f32,
}

impl Slot {
    fn is_active(&self) -> bool {
        self.processor.is_some() && (!self.bypassed || self.wet > 0.0)
    }

    fn is_mixed(&self) -> bool {
        self.bypassed || self.wet < 1.0
    }
}

type Stereo = [[f32; MAX_BLOCK]; 2];

pub(crate) struct Track {
    pub key: TrackKey,
    /// Where the track is in the current plan. It is silent without a place.
    pub place: Option<usize>,
    pub performance: Performance,
    /// It was removed, and is fading out.
    pub is_leaving: bool,
    /// The latency of all processors together, as of this callback.
    pub latency: usize,
    meter: Arc<PeakMeter>,
    slots: [Slot; MAX_SLOTS],
    /// Whether slot 0 is in use.
    is_instrument: bool,

    /// The slot that has the block now, and whether it was begun already.
    stage: usize,
    has_begun: bool,
    signal: Box<Stereo>,
    /// The signal before an effect that is fading in or out.
    dry: Box<Stereo>,

    /// Audio clips that join the signal after the instrument.
    clips: Box<Stereo>,
    has_clips: bool,
    clips_delay: DelayLine,
    tail: Tail,

    delay: DelayLine,
    fader: Fader,
    /// The fader does not glide to its first place.
    is_new: bool,
    peaks: [f32; 2],
    bypass_step: f32,
    /// Nothing was rendered yet, so nothing can click.
    is_unheard: bool,
}

impl Track {
    pub fn new(key: TrackKey, sample_rate: f64, meter: Arc<PeakMeter>) -> Box<Self> {
        let silence = || Box::new([[0.0; MAX_BLOCK]; 2]);
        Box::new(Self {
            key,
            place: None,
            performance: Performance::new(),
            is_leaving: false,
            latency: 0,
            meter,
            slots: Default::default(),
            is_instrument: false,
            stage: 0,
            has_begun: false,
            signal: silence(),
            dry: silence(),
            clips: silence(),
            has_clips: false,
            clips_delay: DelayLine::new(),
            tail: Tail::new(Fades::new(sample_rate).jump as usize),
            delay: DelayLine::new(),
            fader: Fader::new(sample_rate),
            is_new: true,
            peaks: [0.0; 2],
            bypass_step: (1.0 / (BYPASS_SECONDS * sample_rate)) as f32,
            is_unheard: true,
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
        if slot == 0 {
            self.performance.forget();
        }
        let Some(place) = self.slots.get_mut(slot) else {
            return processor;
        };
        // An effect fades in.
        let at_once = slot == 0 || self.is_unheard;
        place.wet = if at_once && !place.bypassed { 1.0 } else { 0.0 };
        std::mem::replace(&mut place.processor, processor)
    }

    pub fn set_bypass(&mut self, slot: usize, bypassed: bool) {
        let Some(place) = self.slots.get_mut(slot) else {
            return;
        };
        if slot == 0 && !bypassed && place.wet == 0.0 {
            // It was told nothing meanwhile.
            self.performance.forget();
        }
        place.bypassed = bypassed;
    }

    /// Takes over what the plan says about this track.
    pub fn follow(&mut self, track: &PlanTrack) {
        let gain = if track.muted { 0.0 } else { track.gain };
        let gain = if gain.is_finite() { gain } else { 0.0 };
        let gains = pan_gains(track.pan).map(|side| side * gain);
        if std::mem::take(&mut self.is_new) {
            self.fader.jump(gains);
        } else {
            self.fader.glide(gains);
        }
        self.is_instrument = track.is_instrument;
        self.performance.follow(track);
    }

    pub fn measure_latency(&self) -> usize {
        (self.slots.iter().skip(usize::from(!self.is_instrument)))
            .map(|slot| self.latency_of(slot))
            .fold(0, usize::saturating_add)
    }

    fn latency_of(&self, slot: &Slot) -> usize {
        match &slot.processor {
            Some(processor) if slot.is_active() => processor.latency() as usize,
            _ => 0,
        }
    }

    /// Playback has stopped or jumped. The instrument lets go of what the plan
    /// holds, and with `stop_live` of everything.
    pub fn let_go(&mut self, stop_live: bool) {
        self.performance.release_plan();
        self.performance.chase();
        if stop_live {
            self.performance.release_live();
        }
        if stop_live || !self.performance.is_played_live() {
            self.processors().for_each(|processor| processor.reset());
        }
    }

    /// The track is no longer in the plan. It fades out, and then it can go.
    pub fn leave(&mut self) {
        self.is_leaving = true;
        self.fader.glide([0.0; 2]);
    }

    pub fn has_faded_out(&self) -> bool {
        self.fader.is_silent()
    }

    /// Crossfades from some clips to others during the next moment. The new ones
    /// play by themselves; only the difference has to be added. A clip that would
    /// start at `frame` or later was never heard, so there is nothing to fade.
    pub fn fade_to(
        &mut self,
        old: &[PlanClip],
        new: &[PlanClip],
        stretch: &Stretch,
        frame: u64,
        fades: Fades,
    ) {
        if old.is_empty() && new.is_empty() {
            return;
        }
        // Nothing uses the buffers for the signal between blocks.
        let [left, right] = &mut *self.signal;
        self.tail.restart();
        let mut done = 0;
        while done < self.tail.frames() {
            let frames = (self.tail.frames() - done).min(MAX_BLOCK);
            let from = frame + done as u64;
            for (clips, sign) in [(old, 1.0), (new, -1.0)] {
                let (left, right) = (&mut left[..frames], &mut right[..frames]);
                left.fill(0.0);
                right.fill(0.0);
                add_started_clips(clips, stretch, frame as i64, from, fades, left, right);
                self.tail.add(done, sign, left, right);
            }
            done += frames;
        }
    }

    /// Writes down what the track has to play in this block, and lets the first
    /// processor begin with it.
    pub fn start(
        &mut self,
        track: &PlanTrack,
        facts: Facts,
        window: Option<Window<impl Fn(Ticks) -> u32>>,
        live: &[NoteEvent],
        block: &Block,
    ) {
        self.is_unheard = false;
        self.performance
            .prepare(track, facts.controls_used, window, live);

        let frames = block.frames;
        let clips = if self.is_instrument {
            &mut self.clips
        } else {
            &mut self.signal
        };
        let [left, right] = &mut **clips;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        left.fill(0.0);
        right.fill(0.0);
        self.has_clips = !track.clips.is_empty() || !self.tail.is_empty();
        if self.has_clips {
            if let Some(from) = block.from {
                let (stretch, fades) = (block.stretch, block.fades);
                let clips = skip_past(&track.clips, facts.longest_clip, stretch, from, fades);
                add_clips(clips, stretch, from, fades, left, right);
            }
            self.tail.add_to(left, right);
        }
        if self.is_instrument {
            self.signal[0][..frames].fill(0.0);
            self.signal[1][..frames].fill(0.0);
        }

        self.stage = usize::from(!self.is_instrument);
        self.has_begun = false;
        self.skip_empty_slots(frames);
        self.begin(block);
    }

    /// Lets the processor of the current slot begin, if it can.
    fn begin(&mut self, block: &Block) {
        let Some(slot) = self.slots.get_mut(self.stage) else {
            return;
        };
        let [left, right] = &mut *self.signal;
        let (left, right) = (&mut left[..block.frames], &mut right[..block.frames]);
        if slot.is_mixed() {
            self.dry[0][..block.frames].copy_from_slice(left);
            self.dry[1][..block.frames].copy_from_slice(right);
        }
        let notes = notes_for(self.stage, &self.performance);
        if let Some(processor) = &mut slot.processor {
            self.has_begun = processor.begin(block.transport, notes, block.deadline, left, right);
        }
    }

    /// Goes on with the block, and waits for processors until `until` at most.
    /// Returns whether it is done.
    pub fn go_on(&mut self, block: &Block, until: Instant) -> bool {
        while let Some(slot) = self.slots.get_mut(self.stage) {
            let [left, right] = &mut *self.signal;
            let (left, right) = (&mut left[..block.frames], &mut right[..block.frames]);
            if let Some(processor) = &mut slot.processor {
                if self.has_begun {
                    if !processor.finish(until, left, right) {
                        if Instant::now() < block.deadline {
                            return false;
                        }
                        left.fill(0.0);
                        right.fill(0.0);
                    }
                } else {
                    let notes = notes_for(self.stage, &self.performance);
                    processor.process(block.transport, notes, block.deadline, left, right);
                }
            }
            self.leave_slot(block.frames);
            self.begin(block);
        }
        true
    }

    /// The processor of the current slot is done.
    fn leave_slot(&mut self, frames: usize) {
        self.has_begun = false;
        let slot = &mut self.slots[self.stage];
        let [left, right] = &mut *self.signal;
        for sample in left[..frames].iter_mut().chain(&mut right[..frames]) {
            // Even a finite sample can overflow in a feedback loop. Leave 120 dB
            // of headroom for effects that expect a hot input.
            if !sample.is_finite() || sample.abs() > 1_000_000.0 {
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
                processor.reset();
            }
        }
        self.add_clips_after(self.stage, frames);
        self.stage += 1;
        self.skip_empty_slots(frames);
    }

    fn skip_empty_slots(&mut self, frames: usize) {
        while let Some(slot) = self.slots.get(self.stage)
            && !slot.is_active()
        {
            self.add_clips_after(self.stage, frames);
            self.stage += 1;
        }
    }

    /// The audio clips of an instrument track join after the instrument, and wait
    /// as long as its notes take.
    fn add_clips_after(&mut self, stage: usize, frames: usize) {
        if stage != 0 || !self.has_clips {
            return;
        }
        let latency = self.latency_of(&self.slots[0]);
        let [left, right] = &mut *self.clips;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        self.clips_delay.process(latency, left, right);
        for (signal, clips) in self.signal.iter_mut().zip([left, right]) {
            for (signal, clip) in signal.iter_mut().zip(clips) {
                *signal += *clip;
            }
        }
    }

    /// Adds the finished block to the mix, `delay` frames late.
    pub fn mix_into(&mut self, delay: usize, mix: &mut Stereo, frames: usize) {
        let [left, right] = &mut *self.signal;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        self.delay.process(delay, left, right);
        if self.fader.is_silent() {
            return;
        }
        self.fader.apply(left, right);
        for ((channel, mix), peak) in [left, right].into_iter().zip(mix).zip(&mut self.peaks) {
            for (sample, mix) in channel.iter().zip(mix) {
                *mix += sample;
                *peak = peak.max(sample.abs());
            }
        }
    }

    /// Tells the meter about the callback that is ending.
    pub fn publish_peaks(&mut self) {
        self.meter.raise(std::mem::take(&mut self.peaks));
    }
}

#[cfg(test)]
impl Track {
    pub fn last_sample(&self) -> f32 {
        self.signal[0][0]
    }
}

fn notes_for(slot: usize, performance: &Performance) -> &[NoteEvent] {
    match slot {
        0 => performance.events(),
        _ => &[],
    }
}
