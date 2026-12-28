//! The filter of a voice. Until part 2 brings it, all sounds pass as they are.

use super::{parameters::Values, step::Lane};

#[derive(Default)]
pub struct Filter;

impl Filter {
    /// Before each step.
    pub fn next(&mut self, _: &Values) {}

    /// The next `n` samples of a step, of which `done` are over.
    pub fn run(&mut self, _done: usize, _n: usize, _: &mut [Lane; 2]) {}
}
