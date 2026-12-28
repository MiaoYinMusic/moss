//! From twice the rate of the song to the rate of the song.

/// One channel of the filter that takes away what lies above the song.
#[derive(Default)]
pub struct Half;

impl Half {
    /// Two samples in, one out.
    // Step 4 brings the filter with its eight coefficients. Until then this is the average.
    #[inline(always)]
    pub fn down(&mut self, first: f32, second: f32) -> f32 {
        (first + second) * 0.5
    }
}
