//! Edit MIDI effect settings.

use super::*;
use MidiEffect::*;

impl Panel {
    pub(super) fn midi(&self, fx: MidiEffect, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let body = div().absolute().inset_0();
        match fx {
            // They have their windows in `family`.
            Arpeggiator | Chord => body,
            Transposer => body
                .child(params.row(area(12., 52., 468., 88.), &[3020, 3021, 3022]))
                .child(hint(t!(
                    "Shift first, then round to the nearest scale tone."
                ))),
            Velocity => body
                .child(params.row(area(12., 52., 468., 88.), &[3030, 3031, 3032, 3033, 3034]))
                .child(hint(t!("Fixed at 0 uses Scale. Key Track pivots at C3."))),
            NoteRepeater => body
                .child(params.row(area(12., 52., 468., 88.), &[3040, 3041, 3042, 3043]))
                .child(hint(t!(
                    "Pitch and velocity changes add up with each repeat."
                ))),
            Randomizer => body
                .child(params.row(area(12., 52., 468., 88.), &[3050, 3051, 3052, 3053]))
                .child(hint(t!(
                    "Delay is in ticks, with 960 ticks per quarter note."
                ))),
        }
    }
}

fn hint(text: &'static str) -> Div {
    area(12., 151., 468., 38.)
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::lcd())
        .text_color(theme::text_dim())
        .rounded(px(6.))
        .child(text)
}
