//! An envelope of the Wave Synth.

use super::*;

impl Panel {
    pub(super) fn envelope_knobs(&self, params: &Parameters, frame: Div, first: u16) -> Div {
        row(
            params,
            frame,
            &[first, first + 1, first + 2, first + 3, first + 4],
        )
    }
}
