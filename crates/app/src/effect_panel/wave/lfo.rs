//! An LFO of the Wave Synth.

use super::*;

impl Panel {
    pub(super) fn lfo_knobs(&self, params: &Parameters, frame: Div, first: u16) -> Div {
        let is_synced = params.value(first + 2) != 0.;
        let speed = first + if is_synced { 3 } else { 1 };
        row(
            params,
            frame,
            &[first, speed, first + 2, first + 4, first + 5],
        )
    }
}
