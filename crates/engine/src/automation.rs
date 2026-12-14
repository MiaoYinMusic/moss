//! All automation reads the same clock. Keep the original block boundaries
//! with it so a delayed read never interpolates across a loop or a seek.

use crate::mixer::DelayLine;
use crate::plan::{PlanParameter, PlanTrack};
use crate::processor::{MAX_BLOCK, MAX_EVENTS, MAX_LATENCY, NoteEvent, NoteKind};
use crate::track::PrintInput;

const STEP: usize = 64;
// The start of the interpolation interval may precede the delayed
// sample by almost another step.
const LENGTH: usize = MAX_LATENCY + MAX_BLOCK + STEP;

#[derive(Default)]
pub(crate) struct Timeline {
    frames: Vec<Position>,
    start: usize,
    filled: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Position {
    pub tick: f64,
    pub step: usize,
    pub offset: usize,
}

impl Timeline {
    pub fn new(tracks: &[PlanTrack]) -> Self {
        let automated = tracks.iter().any(|track| {
            let a = &track.automation;
            a.volume.is_some()
                || a.pan.is_some()
                || a.mute.is_some()
                || !a.parameters.is_empty()
                || track.sends.iter().any(|s| s.curve.is_some())
        });
        Self {
            frames: Vec::with_capacity(if automated { LENGTH } else { 0 }),
            ..Self::default()
        }
    }

    pub fn inherit(&mut self, old: &mut Self) {
        if self.frames.capacity() > 0 && !old.frames.is_empty() {
            std::mem::swap(self, old);
        }
    }

    pub fn push(&mut self, tick: f64, speed: f64, frames: usize) {
        if self.frames.capacity() == 0 {
            return;
        }
        self.start = self.filled % LENGTH;
        for i in 0..frames {
            let position = Position {
                tick: tick + speed * i as f64,
                offset: i % STEP,
                step: (STEP - i % STEP).min(frames - i),
            };
            // Capacity is reserved at compilation. Replacing a plan does
            // not need to zero a second copy of the whole history.
            if self.frames.len() < LENGTH {
                self.frames.push(position);
            } else {
                self.frames[(self.start + i) % LENGTH] = position;
            }
        }
        self.filled += frames;
    }

    pub fn at(&self, delay: usize, i: usize) -> Position {
        let Some(first) = self.frames.first() else {
            return Position {
                tick: 0.0,
                offset: 0,
                step: STEP,
            };
        };
        let back = delay.saturating_sub(i);
        if self.filled < LENGTH && back > self.start {
            // Before the first sound, hold its initial value.
            return Position {
                tick: first.tick,
                offset: 0,
                step: (back - self.start).min(STEP),
            };
        }
        self.frames[(self.start + LENGTH + i - delay) % LENGTH]
    }
}

#[derive(Default)]
pub(crate) struct TrackState {
    last: Vec<f32>,
    pub residual: [f32; 2],
    /// An instrument accepting other tracks must wait for them too.
    pub instrument_delay: Option<DelayLine>,
    pub prints: Vec<PrintInput>,
}

impl TrackState {
    pub fn new(track: &PlanTrack, has_input: bool, sample_rate: f64) -> Self {
        Self {
            prints: PrintInput::prepare(track, sample_rate),
            residual: [0.0; 2],
            last: vec![f32::NAN; track.automation.parameters.len()],
            instrument_delay: (has_input && track.is_instrument).then(DelayLine::new),
        }
    }

    pub fn inherit(&mut self, new: &PlanTrack, old: &mut Self, previous: &PlanTrack) {
        for (value, extra) in self.residual.iter_mut().zip(old.residual) {
            *value += extra;
        }
        if self.instrument_delay.is_some() && old.instrument_delay.is_some() {
            std::mem::swap(&mut self.instrument_delay, &mut old.instrument_delay);
        }
        // The track has taken the buffers it needs. Send the rest back
        // to the main thread with the old plan.
        std::mem::swap(&mut self.prints, &mut old.prints);
        let key = |p: &PlanParameter| (p.slot, p.parameter);
        let mut before = previous
            .automation
            .parameters
            .iter()
            .zip(&old.last)
            .peekable();
        for (parameter, value) in new.automation.parameters.iter().zip(&mut self.last) {
            while before.peek().is_some_and(|(p, _)| key(p) < key(parameter)) {
                before.next();
            }
            if let Some(&(p, v)) = before.peek()
                && key(p) == key(parameter)
            {
                *value = *v;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Knobs {
    next: usize,
    inserted: bool,
}

impl Knobs {
    pub fn forget(&mut self) {
        self.inserted = true;
    }

    pub fn add(
        &mut self,
        slot: usize,
        delay: usize,
        automation: &mut Automation,
        events: &mut Vec<NoteEvent>,
    ) {
        let all = &automation.track.automation.parameters;
        let start = all.partition_point(|p| p.slot < slot);
        let end = all.partition_point(|p| p.slot <= slot);
        if start == end {
            return;
        }
        let knobs = &all[start..end];
        let last = &mut automation.state.last[start..end];
        if std::mem::take(&mut self.inserted) {
            last.fill(f32::NAN);
        }
        let mut i = 0;
        let mut insert = 0;
        while i < automation.frames {
            let position = automation.timeline.at(delay, i);
            let offset = i as u32;
            while insert < events.len() && events[insert].offset <= offset {
                insert += 1;
            }
            let first = self.next % knobs.len();
            for n in 0..knobs.len() {
                let index = (first + n) % knobs.len();
                let knob = &knobs[index];
                let value = knob.curve.at(position.tick).clamp(0.0, 1.0) as f32;
                if last[index] == value || !value.is_finite() {
                    continue;
                }
                if events.len() == MAX_EVENTS {
                    // Retry this knob first next block. Only delivered values
                    // are remembered, so even a final, level value catches up.
                    self.next = index;
                    return;
                }
                last[index] = value;
                let kind = NoteKind::Parameter {
                    id: knob.parameter,
                    value,
                };
                events.insert(
                    insert,
                    NoteEvent {
                        offset,
                        kind,
                        key: 0,
                    },
                );
                insert += 1;
            }
            i += position.step;
        }
    }
}

pub(crate) struct Automation<'a> {
    pub track: &'a PlanTrack,
    pub timeline: &'a Timeline,
    pub state: &'a mut TrackState,
    pub frames: usize,
}
