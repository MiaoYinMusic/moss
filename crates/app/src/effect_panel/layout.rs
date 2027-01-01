//! Arrange controls.

use super::*;

impl Panel {
    pub(super) fn groups(&self, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let body = div().absolute().inset_0();
        match self.data.effect {
            Face::Midi(fx) => self.midi(fx, cx),
            Face::Instrument(kind) => self.instrument(kind, cx),
            Face::Fx(Effect::Gain) => body
                .child(params.row(area(12., 87., 342., 87.), &[0, 1, 2]))
                .child(params.row(area(12., 179., 342., 29.), &[3, 6]))
                .child(params.row(area(12., 213., 342., 29.), &[4, 5]))
                .child(params.row(area(12., 247., 342., 87.), &[8, 9, 10]))
                .child(params.row(area(12., 339., 342., 48.), &[7, 11])),
            Face::Fx(Effect::Limiter) => body
                .child(params.row(area(12., 188., 392., 84.), &[0, 1, 2]))
                .child(params.row(area(12., 276., 392., 48.), &[3, 28, 26])),
            Face::Fx(Effect::Gate) => body
                .child(params.row(area(12., 190., 496., 78.), &[0, 1, 5]))
                .child(params.row(area(12., 272., 496., 78.), &[2, 3, 4, 24, 26]))
                .child(params.row(area(12., 354., 496., 78.), &[12, 21, 22, 23])),
            // The Compressor has its window in `dynamics`, Reverb and Delay have theirs in `family`.
            Face::Fx(Effect::Eq | Effect::Compressor | Effect::Reverb | Effect::Delay) => body,
        }
    }
}
