//! All automation reads the same clock, including after a loop or seek.

use crate::engine::playback_plan::{PlanParameter, PlanTrack};
use crate::processor::{MAX_BLOCK, MAX_EVENTS, MAX_LATENCY, NoteEvent, NoteKind};
use crate::renderer::mixer::DelayLine;
use crate::renderer::track::PrintInput;

pub(crate) const STEP: usize = 64;
// Keep the previous sample too, to spot a point at the start of a block.
const LENGTH: usize = MAX_LATENCY + MAX_BLOCK + 1;

#[derive(Default)]
pub(crate) struct Timeline {
    frames: Vec<Position>,
    start: usize,
    filled: usize,
    playing_from: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Position {
    pub tick: f64,
    pub span: [f64; 2],
    pub step: usize,
    pub offset: usize,
}

impl Timeline {
    pub fn new(tracks: &[PlanTrack]) -> Self {
        let automated = tracks.iter().any(|track| {
            let a = &track.automation;
            track.punch.is_some()
                || a.volume.is_some()
                || track
                    .remotes
                    .iter()
                    .any(|r| r.mute.is_some() || r.volume.is_some())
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

    /// Don't look back into a stopped transport. Before the first sound
    /// hold the starting position, even when Record started elsewhere.
    pub fn input_tick(&self, delay: usize, i: usize) -> f64 {
        self.at(delay.min(self.start + i - self.playing_from), i)
            .tick
    }

    pub fn push(&mut self, frame: u64, frames: usize, playing: bool, tick: impl Fn(u64) -> f64) {
        if self.frames.capacity() == 0 {
            return;
        }
        self.start = self.filled;
        if !playing {
            self.playing_from = self.start + frames;
        }
        for i in 0..frames {
            // Anchor parameter updates to playback, not the device buffer.
            let at = frame + i as u64;
            let offset = at as usize % STEP;
            let start = at - offset as u64;
            let position = Position {
                tick: tick(at),
                span: [tick(start), tick(start + STEP as u64 - 1)],
                offset,
                step: (STEP - offset).min(frames - i),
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
                span: [0.; 2],
                offset: 0,
                step: STEP,
            };
        };
        let back = delay.saturating_sub(i);
        if self.filled < LENGTH && back > self.start {
            // Before the first sound, hold its initial value.
            return Position {
                tick: first.tick,
                span: [first.tick; 2],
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
    pub pair_delay: Option<(usize, DelayLine)>,
    pub prints: Vec<PrintInput>,
    pub midi: Option<moss_project_model::MidiPlayer>,
    /// The notes that playback from the middle can start late.
    pub notes_by_key: Vec<usize>,
}

impl TrackState {
    pub fn new(track: &PlanTrack, has_input: bool, sample_rate: f64) -> Self {
        // Seeking must not scan the whole score on the audio thread.
        let mut notes_by_key = Vec::new();
        if track.midi_fx.is_none() && !track.is_one_shot {
            notes_by_key.extend(0..track.notes.len());
            notes_by_key.sort_by_key(|&i| track.notes[i].key);
        }
        Self {
            notes_by_key,
            prints: PrintInput::prepare(track, sample_rate),
            midi: track.midi_fx.as_ref().map(|_| Default::default()),
            residual: [0.0; 2],
            last: vec![f32::NAN; track.automation.parameters.len()],
            pair_delay: None,
            instrument_delay: (has_input && track.is_instrument).then(DelayLine::new),
        }
    }

    pub fn inherit(&mut self, new: &PlanTrack, old: &mut Self, previous: &PlanTrack) {
        if crate::renderer::midi_performance::same_score(new, previous) {
            std::mem::swap(&mut self.midi, &mut old.midi);
        } else if let (Some(player), Some(old)) = (&mut self.midi, &old.midi)
            && let (Some(score), Some(before)) = (&new.midi_fx, &previous.midi_fx)
        {
            player.carry_on(score, old, before);
        }
        for (value, extra) in self.residual.iter_mut().zip(old.residual) {
            *value += extra;
        }
        if new.input == previous.input
            && let (Some((_, new)), Some((_, old))) = (&mut self.pair_delay, &mut old.pair_delay)
        {
            std::mem::swap(new, old);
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
        let timeline = automation.timeline;
        while i < automation.frames {
            let position = timeline.at(delay, i);
            let end = (i + position.step).min(automation.frames);
            let previous = timeline.at(delay + 1, i).tick;
            let until = timeline.at(delay, end - 1).tick;
            let first = self.next % knobs.len();
            for n in 0..knobs.len() {
                let index = (first + n) % knobs.len();
                let knob = &knobs[index];
                // A move can fit entirely between two regular updates. Visit
                // its points without rechecking every other knob each time.
                let points = knob.curve.points();
                let mut at = i;
                while at < end {
                    let tick = timeline.at(delay, at).tick;
                    let next = points.partition_point(|p| p.0 as f64 <= tick);
                    let due = at != i
                        || position.offset == 0
                        || !last[index].is_finite()
                        || (next > 0 && points[next - 1].0 as f64 > previous);
                    if due && !send_value(knob, tick, at as u32, &mut last[index], events) {
                        // Retry this knob first next block.
                        self.next = index;
                        return;
                    }
                    let Some(&(point, ..)) = points.get(next) else {
                        break;
                    };
                    if point as f64 > until {
                        break;
                    }
                    at += 1;
                    while at < end && timeline.at(delay, at).tick < point as f64 {
                        at += 1;
                    }
                }
            }
            i = end;
        }
    }
}

/// Remember only delivered values, so even a final, level value catches up.
fn send_value(
    knob: &PlanParameter,
    tick: f64,
    offset: u32,
    last: &mut f32,
    events: &mut Vec<NoteEvent>,
) -> bool {
    let value = knob.curve.at(tick).clamp(0.0, 1.0) as f32;
    if !value.is_finite() || *last == value {
        return true;
    }
    if events.len() == MAX_EVENTS {
        return false;
    }
    *last = value;
    let insert = events.partition_point(|event| event.offset <= offset);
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
    true
}

pub(crate) struct Automation<'a> {
    pub track: &'a PlanTrack,
    pub timeline: &'a Timeline,
    pub state: &'a mut TrackState,
    pub frames: usize,
}
