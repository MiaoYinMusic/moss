//! What moves the knobs of a voice. Until part 2 brings the modulations, nothing does.

use super::parameters::Values;

/// What a voice knows about its note, from 0 to 1.
#[expect(dead_code, reason = "part 2 reads it")]
pub struct Sources {
    pub velocity: f64,
    pub key: f64,
    pub random: f64,
}

/// The knobs as a voice hears them in the next step.
pub fn moved<'a>(knobs: &'a Values, _: &Sources) -> &'a Values {
    knobs
}
