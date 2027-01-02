//! Arrange controls.

use super::*;

impl Panel {
    pub(super) fn groups(&self, cx: &Context<Self>) -> Div {
        match self.data.effect {
            Face::Instrument(kind) => self.instrument(kind, cx),
            Face::Midi(_) | Face::Fx(_) => unreachable!("its window draws it"),
        }
    }
}
