//! The way of a plugin's processor into the engine and out again.
//!
//! An effect that moves keeps its plugin, its window and its settings. So the
//! engine only borrows the processors.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use moss_engine::{AudioProcessor, Engine, NoteEvent, Transport};
use moss_model::TrackId;

use crate::state::key_of;

/// A bypass fades within 5 ms. Taking an effect out is abrupt, so it is bypassed
/// for this long before.
const FADE: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    pub track: TrackId,
    /// 0 is the instrument.
    pub index: usize,
}

/// Where the processor is.
pub(super) enum Seat {
    /// Not loaded yet, or closed.
    Nowhere,
    /// It waits here for its place.
    Waiting(Box<dyn AudioProcessor>),
    Playing {
        place: Place,
        back: Return,
        bypassed: bool,
    },
    /// Bypassed, and taken out soon.
    Fading(Place, Return, Instant),
    /// The audio thread sends it back.
    Returning(Return),
}

type Return = mpsc::Receiver<Box<dyn AudioProcessor>>;

impl Seat {
    pub fn place(&self) -> Option<Place> {
        match self {
            Self::Playing { place, .. } | Self::Fading(place, ..) => Some(*place),
            _ => None,
        }
    }

    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Playing { .. })
    }

    /// Goes a step further towards its return. Call it in every tick.
    pub fn leave(&mut self, engine: &mut Engine, now: Instant) {
        *self = match std::mem::replace(self, Self::Nowhere) {
            Self::Playing { place, back, .. } => {
                engine.set_bypass(key_of(place.track), place.index, true);
                Self::Fading(place, back, now)
            }
            Self::Fading(place, back, since) if now >= since + FADE => {
                engine.set_processor(key_of(place.track), place.index, None);
                Self::Returning(back)
            }
            Self::Returning(back) => match back.try_recv() {
                Ok(processor) => Self::Waiting(processor),
                Err(mpsc::TryRecvError::Empty) => Self::Returning(back),
                Err(mpsc::TryRecvError::Disconnected) => Self::Nowhere,
            },
            other => other,
        };
    }

    /// Lends the processor to the engine, if it is here. The place must be free.
    pub fn take(&mut self, place: Place, engine: &mut Engine) {
        *self = match std::mem::replace(self, Self::Nowhere) {
            Self::Waiting(processor) => {
                let (owner, back) = mpsc::channel();
                let lent = Lent {
                    processor: Some(processor),
                    owner,
                };
                // The bypass belongs to the place. The one before has left it on.
                engine.set_bypass(key_of(place.track), place.index, false);
                engine.set_processor(key_of(place.track), place.index, Some(Box::new(lent)));
                Self::Playing {
                    place,
                    back,
                    bypassed: false,
                }
            }
            other => other,
        };
    }

    pub fn bypass(&mut self, on: bool, engine: &mut Engine) {
        if let Self::Playing {
            place, bypassed, ..
        } = self
            && *bypassed != on
        {
            *bypassed = on;
            engine.set_bypass(key_of(place.track), place.index, on);
        }
    }
}

/// Sends the processor back to its owner when the engine's user drops it, which
/// happens on the main thread. Without an owner, it is dropped there.
struct Lent {
    /// Until it is dropped.
    processor: Option<Box<dyn AudioProcessor>>,
    owner: mpsc::Sender<Box<dyn AudioProcessor>>,
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(processor) = self.processor.take() {
            let _ = self.owner.send(processor);
        }
    }
}

/// Passes on everything, also what has a default.
impl AudioProcessor for Lent {
    fn lead_in(&self) -> Duration {
        let processor = self.processor.as_ref();
        processor.map_or(Duration::ZERO, |processor| processor.lead_in())
    }

    fn begin_callback(&mut self, frames: usize) {
        if let Some(processor) = &mut self.processor {
            processor.begin_callback(frames);
        }
    }

    fn reset(&mut self) {
        if let Some(processor) = &mut self.processor {
            processor.reset();
        }
    }

    fn silence(&mut self) {
        if let Some(processor) = &mut self.processor {
            processor.silence();
        }
    }

    fn has_pending_echo(&self) -> bool {
        let processor = self.processor.as_ref();
        processor.is_some_and(|processor| processor.has_pending_echo())
    }

    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        if let Some(processor) = &mut self.processor {
            processor.process(transport, notes, deadline, left, right);
        }
    }

    fn begin(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &[f32],
        right: &[f32],
    ) -> bool {
        let processor = self.processor.as_mut();
        processor.is_some_and(|processor| processor.begin(transport, notes, deadline, left, right))
    }

    fn finish(&mut self, until: Instant, left: &mut [f32], right: &mut [f32]) -> bool {
        let processor = self.processor.as_mut();
        processor.is_none_or(|processor| processor.finish(until, left, right))
    }

    fn latency(&self) -> u32 {
        let processor = self.processor.as_ref();
        processor.map_or(0, |processor| processor.latency())
    }
}

/// Gives every effect of a track a place from 1 to `last`, in their order, and moves
/// as few as possible. `now` is where they are. Those at the end get none if there
/// are too many.
pub(super) fn places(now: &[Option<usize>], last: usize) -> Vec<Option<usize>> {
    let mut before = 0;
    let mut places = Vec::with_capacity(now.len());
    for place in now {
        before = place.filter(|place| *place > before).unwrap_or(before + 1);
        places.push(Some(before));
    }
    if before > last {
        // Close the gaps.
        return (1..=now.len())
            .map(|place| (place <= last).then_some(place))
            .collect();
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo(bool);

    impl AudioProcessor for Echo {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
        }

        fn silence(&mut self) {
            self.0 = false;
        }

        fn has_pending_echo(&self) -> bool {
            self.0
        }
    }

    #[test]
    fn an_effect_that_is_switched_off_forgets_its_echo() {
        let (owner, _back) = mpsc::channel();
        let processor: Option<Box<dyn AudioProcessor>> = Some(Box::new(Echo(true)));
        let mut lent = Lent { processor, owner };
        assert!(lent.has_pending_echo());
        lent.silence();
        assert!(!lent.has_pending_echo());
    }

    #[test]
    fn effects_move_only_if_they_must() {
        let places = |now: &[usize]| -> Vec<usize> {
            let now: Vec<_> = now
                .iter()
                .map(|place| (*place > 0).then_some(*place))
                .collect();
            let places = places(&now, 8);
            places.into_iter().map(Option::unwrap_or_default).collect()
        };
        // 0 is one that has no place yet.
        assert_eq!(places(&[0, 0]), [1, 2]);
        assert_eq!(places(&[1, 3]), [1, 3], "one was removed");
        assert_eq!(places(&[1, 0, 3]), [1, 2, 3], "its place is used again");
        assert_eq!(places(&[1, 0, 2, 4]), [1, 2, 3, 4]);
        assert_eq!(places(&[2, 1]), [2, 3], "only one of two moves");
        assert_eq!(places(&[3, 8, 0]), [1, 2, 3]);
        assert_eq!(places(&[0; 10]), [1, 2, 3, 4, 5, 6, 7, 8, 0, 0]);
    }
}
