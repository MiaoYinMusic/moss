//! The effects behind all voices. Until part 3 brings them, the sound passes as it is.

use super::parameters::Values;

#[derive(Default)]
pub struct Effects;

impl Effects {
    /// Before each step.
    pub fn next(&mut self, _: &Values) {}

    /// The next frames of a step, of which `done` are over.
    pub fn run(&mut self, _done: usize, _left: &mut [f32], _right: &mut [f32]) {}
}
