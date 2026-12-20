//! Bind an envelope drawing to four panel controls.
use super::{controls::Target, *};
use widgets::envelope::{Envelope, Handle};

#[derive(Clone, Copy)]
pub(super) struct Grip {
    ids: [u16; 4],
    handle: Handle,
    shape: Envelope,
}

impl Grip {
    pub fn knobs(&self) -> &[u16] {
        let i = self.handle as usize;
        &self.ids[i..=if self.handle == Handle::Decay { 2 } else { i }]
    }

    pub fn key(self) -> String {
        let name = ["attack", "decay", "sustain", "release"][self.handle as usize];
        format!("envelope-{}-{name}", self.ids[0])
    }

    pub fn moved(&mut self, delta: Pos, data: &PanelData, held: &[(u16, f64)]) -> Vec<(u16, f64)> {
        let mut turns = Vec::new();
        let first = self.handle as usize;
        for axis in first..first + self.knobs().len() {
            let id = self.ids[axis];
            let p = data.effect.parameter(id).unwrap();
            let value = data.values[&id];
            let current = p.to_unit(value);
            let owned = held.iter().any(|k| k.0 == id);
            if !owned {
                self.shape.units[axis] = current;
            }
            let unit = self.shape.dragged(self.handle, delta)[axis];
            if owned || unit != current {
                turns.push((
                    id,
                    if unit == current {
                        value
                    } else {
                        p.from_unit(unit)
                    },
                ));
            }
        }
        turns
    }
}

/// Drags give odd numbers. Two decimals are noise next to a drawing.
fn short(p: &Parameter, value: f64) -> String {
    let scale = if value < 10. { 10. } else { 1. };
    p.text((value * scale).round() / scale)
}

impl Panel {
    pub(super) fn envelope(
        &self,
        frame: Div,
        name: &'static str,
        ids: [u16; 4],
        release: bool,
        dim: bool,
        cx: &Context<Self>,
    ) -> Div {
        let shape = Envelope {
            units: ids.map(|id| {
                self.data
                    .effect
                    .parameter(id)
                    .unwrap()
                    .to_unit(self.value(id))
            }),
            width: 419.,
            height: 76.,
            release,
        };
        let mut drawing = shape
            .drawing(dim)
            .id(("envelope", ids[0] as usize))
            .role(gpui::Role::Group)
            .aria_label(name)
            .debug_selector(move || {
                format!("envelope-{}-{}", ids[0], if dim { "dim" } else { "on" })
            });
        for handle in shape.handles() {
            let grip = Grip { ids, handle, shape };
            let active = self.drag.as_ref().is_some_and(
                |d| matches!(d.target, Target::Envelope(g) if g.ids == ids && g.handle == handle),
            );
            drawing = drawing.child(self.target(
                shape.handle(handle, active),
                Target::Envelope(grip),
                cx,
            ));
        }
        let mut row = div()
            .flex()
            .w_full()
            .h(px(26.))
            .when(dim, |d| d.opacity(0.6));
        for (i, id) in ids.into_iter().enumerate() {
            let mut cell = centered().relative().flex_1().h_full().gap(px(6.));
            let letter = div()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .child(["A", "D", "S", "R"][i]);
            if i == 3 && !release {
                row = row.child(cell.child(letter).child("—"));
            } else if let Some(editor) = self.editor(id, cx) {
                row = row.child(cell.child(editor));
            } else {
                let p = self.data.effect.parameter(id).unwrap();
                cell = cell
                    .child(letter)
                    .child(short(p, self.value(id)))
                    .children(self.mark(id))
                    .cursor(CursorStyle::ResizeUpDown)
                    .rounded(px(4.));
                row = row.child(
                    self.target(cell, Target::Knob(id), cx)
                        .hover(|s| s.bg(theme::control_hover())),
                );
            }
        }
        frame
            .flex()
            .flex_col()
            .font_features(widgets::even_digits())
            .child(drawing)
            .child(row)
    }
}
