//! Edit MIDI effect settings.

use super::*;
use crate::piano_roll::key_name;
use MidiEffect::*;

impl Panel {
    pub(super) fn midi(&self, fx: MidiEffect, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let body = div().absolute().inset_0();
        match fx {
            Arpeggiator => body
                .child(self.arpeggio(cx))
                .child(params.row(area(12., 146., 552., 48.), &[3000, 3001]))
                .child(params.row(area(12., 201., 438., 88.), &[3002, 3003, 3004, 3006]))
                .child(area(457., 231., 105., 30.).child(params.control(3005, false))),
            Chord => body
                .child(area(12., 46., 160., 51.).child(params.control(3010, false)))
                .child(params.row(
                    area(12., 104., 588., 88.),
                    &[3011, 3012, 3013, 3014, 3015, 3016],
                ))
                .child(self.chord(cx)),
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

    fn arpeggio(&self, cx: &App) -> Div {
        let mut chart = area(12., 46., 552., 94.).bg(theme::lcd()).rounded(px(7.));
        let notes =
            moss_project_model::MidiChain::arpeggio_preview(self.parameters.read(cx).values());
        let scale = 528. / notes[16].start as f32;
        let range = 12. * self.value(3002, cx).round() as f32 - 1.;
        for (i, note) in notes.iter().take(16).enumerate() {
            let start = 12. + scale * note.start as f32;
            let width = scale * (note.end - note.start) as f32;
            chart = chart
                .child(area(start, 8., 1., 78.).bg(if i % 4 == 0 {
                    theme::outline()
                } else {
                    theme::card()
                }))
                .child(
                    area(
                        start,
                        77. - 68. * f32::from(note.key - 60) / range,
                        (width - 1.).max(2.),
                        7.,
                    )
                    .rounded(px(2.))
                    .bg(theme::accent()),
                );
        }
        chart
    }

    fn chord(&self, cx: &Context<Self>) -> Div {
        let key = self.selection.input.unwrap_or(60);
        let mut group = area(181., 48., 415., 48.).flex().items_center().gap_2();
        for (id, label, delta) in [
            ("oct-down", "−12", -12),
            ("key-down", "−", -1),
            ("key-up", "+", 1),
            ("oct-up", "+12", 12),
        ] {
            if delta == 1 {
                group = group.child(centered().w(px(48.)).child(key_name(key)));
            }
            group = group.child(
                widgets::button(id, label)
                    .w(px(38.))
                    .justify_center()
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.selection.input = Some((i32::from(key) + delta).clamp(0, 127) as u8);
                        cx.notify();
                    })),
            );
        }
        let first = moss_project_model::chord_start(key);
        let pitches: Vec<_> = (3011..=3016)
            .filter_map(|id| {
                let v = self.value(id, cx).round() as i32;
                let pitch = i32::from(key) + v;
                (v < 25 && (0..128).contains(&pitch)).then_some(pitch as u8)
            })
            .collect();
        let displayed = if self.value(3010, cx) == 1. {
            self.data
                .values
                .range(first..first + 6)
                .map(|(_, v)| *v as u8)
                .collect()
        } else {
            pitches.clone()
        };
        let label = displayed
            .into_iter()
            .map(key_name)
            .collect::<Vec<_>>()
            .join("  ");
        group = group.child(
            widgets::button("store-chord", t!("Store for Key"))
                .px_2()
                .on_click(cx.listener(move |p, _, _, cx| {
                    cx.emit(PanelEvent::Chord(p.data.slot, key, pitches.clone()));
                })),
        );
        let notes = if label.is_empty() {
            t!("Silent")
        } else {
            &label
        };
        let display = area(12., 204., 588., 78.)
            .bg(theme::lcd())
            .rounded(px(6.))
            .px_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_color(theme::accent())
                    .child(format!("{}    →    {notes}", key_name(key))),
            )
            .child(div().text_color(theme::text_dim()).child(t!(
                "25 st turns a voice off. Store for Key saves these pitches for this input only."
            )));
        div().child(group).child(display)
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
