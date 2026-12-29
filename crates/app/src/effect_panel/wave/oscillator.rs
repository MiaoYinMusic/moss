//! An oscillator, and the two plain ones below it.

use super::*;

impl Panel {
    pub(super) fn oscillator(&self, body: Div, osc: usize, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let first = oscillator_id(osc);
        let left = card(OSC[0], group_of(first));
        let left = match self.wave.cover {
            Some(source) => self.source(left, OSC[0].2, source, cx),
            None => left
                .child(first_line(params, first))
                .child(area(388., 10., 132., 24.).child(params.control(first + 1, true)))
                .child(area(12., 46., 508., 226.).rounded(px(6.)).bg(theme::lcd())),
        };
        let mut right = card(OSC[1], t!("Oscillator"));
        let rows = [
            (6., &[2u16, 3, 4, 14, 15][..], 484.),
            (116., &[5, 6, 7, 12, 13], 484.),
            (222., &[8, 9, 10, 11], 387.),
        ];
        for (y, knobs, width) in rows {
            let ids: Vec<_> = knobs.iter().map(|knob| first + knob).collect();
            right = right.child(row(params, area(8., y, width, 104.), &ids));
        }
        for y in [113., 219.] {
            right = right.child(area(12., y, 476., 1.).bg(theme::divider()));
        }
        // An envelope or LFO beside an oscillator hides its switch and its table.
        body.child(left).child(right)
    }

    pub(super) fn sub(&self, body: Div, params: &Parameters) -> Div {
        let half = |frame, first: u16, knobs: &[u16]| {
            card(frame, group_of(first))
                .child(first_line(params, first))
                .child(area(12., 46., 492., 144.).rounded(px(6.)).bg(theme::lcd()))
                .child(row(params, area(12., 204., 492., 110.), knobs))
        };
        body.child(half(HALVES[0], 4160, &[4161, 4162, 4163]))
            .child(half(HALVES[1], 4170, &[4171, 4172]))
    }
}
