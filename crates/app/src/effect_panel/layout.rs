//! Arrange controls.

use super::*;

impl Panel {
    pub(super) fn groups(&self, cx: &Context<Self>) -> Div {
        match self.data.effect {
            Face::Midi(fx) => self.midi(fx, cx),
            Face::Instrument(kind) => self.instrument(kind, cx),
            Face::Fx(_) => unreachable!("its window draws it"),
        }
    }
}
