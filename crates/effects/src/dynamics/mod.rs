//! Compressor, Gate and Limiter: devices that change the level by the level.

mod answer;
mod compressor;
mod gate;
mod limiter;
mod lookahead;
mod loudness;
mod matching;
pub(crate) mod presets;
mod side_filter;

pub use answer::answer;
pub(super) use compressor::Compressor;
pub use compressor::{compressor_curve, compressor_knee};
pub(super) use gate::Gate;
pub(super) use limiter::Limiter;
pub use limiter::TRUE_PEAK_PHASES;
pub(super) use loudness::Board;
pub use loudness::Loudness;
pub(super) use matching::Pieces;
pub use matching::{Piece, matching_makeup};
pub use side_filter::side_filter_response;

use crate::Effect;

/// What one frame does of a way that is 63 % done after this time.
fn speed(ms: f64, rate: f64) -> f64 {
    -(-1000. / (ms * rate)).exp_m1()
}

/// One period of 40 Hz. A wave with partials has its highest crest only once in a period, so
/// whatever lets go sooner follows the wave and distorts it.
const PERIOD_MS: f64 = 25.;

/// How many frames late the sound of one of these devices is. It depends on nothing but a knob,
/// because the engine asks before the device has heard anything.
pub(crate) fn latency(effect: Effect, knob: impl Fn(u16) -> f64, rate: f64) -> usize {
    match effect {
        Effect::Compressor | Effect::Gate => lookahead::frames(knob(26), rate),
        Effect::Limiter => limiter::latency(knob(26), rate),
        _ => 0,
    }
}

/// What the choice Lookahead of Compressor and Gate means, in milliseconds.
const LOOKAHEAD_MS: [f64; 3] = [0., 1., 5.];
