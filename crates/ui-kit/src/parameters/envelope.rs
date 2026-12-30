//! Bind an envelope drawing to four panel controls.
use super::{
    controls::{area, centered},
    *,
};
use gpui::CursorStyle;
use moss_sound_kit::Stage;
use widgets::envelope::{Envelope, Handle};

#[derive(Clone, Copy)]
struct Grip {
    /// Of attack, decay, sustain, release and, if there is one, hold.
    ids: [u16; 5],
    handle: Handle,
    shape: Envelope,
}

impl Grip {
    fn knobs(&self) -> &[u16] {
        let i = self.handle as usize;
        &self.ids[i..=if self.handle == Handle::Decay { 2 } else { i }]
    }

    fn key(self) -> String {
        let name = ["attack", "decay", "sustain", "release", "hold"][self.handle as usize];
        format!("envelope-{}-{name}", self.ids[0])
    }

    fn moved(&mut self, delta: Pos, data: &Parameters, held: &[(u16, f64)]) -> Vec<(u16, f64)> {
        if self.handle == Handle::Hold {
            let p = data.parameter(self.ids[4]);
            return vec![(p.id, p.from_unit(self.shape.held(delta)))];
        }
        let mut turns = Vec::new();
        let first = self.handle as usize;
        for axis in first..first + self.knobs().len() {
            let id = self.ids[axis];
            let p = data.parameter(id);
            let value = data.value(id);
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

/// What an envelope is made of.
#[derive(Clone, Copy)]
pub struct EnvelopeKnobs {
    /// Attack, Decay, Sustain and Release.
    pub ids: [u16; 4],
    /// Whether there is a Release now.
    pub release: bool,
    /// The level at a fraction of a stage, as `envelope_level` of the sound-kit.
    pub level: fn(Stage, f64, f64) -> f64,
}

impl Parameters {
    /// What a hand moves in a drawing of an envelope: attack, decay, sustain, release and hold.
    /// Panics for an unknown parameter ID.
    pub fn envelope_handles(
        &self,
        shape: Envelope,
        [attack, decay, sustain, release]: [u16; 4],
        hold: Option<u16>,
        color: gpui::Hsla,
    ) -> Vec<gpui::Stateful<Div>> {
        let ids = [attack, decay, sustain, release, hold.unwrap_or(attack)];
        let handle = |handle| {
            let grip = Grip { ids, handle, shape };
            let face = shape.handle(handle, self.active(&grip.key()), color);
            self.handle(face, grip)
        };
        shape.handles().map(handle).collect()
    }

    /// Panics for an unknown parameter ID.
    pub fn envelope_card(
        &self,
        frame: Div,
        name: &'static str,
        knobs: EnvelopeKnobs,
        dim: bool,
        top: f32,
    ) -> Div {
        let EnvelopeKnobs {
            ids,
            release,
            level,
        } = knobs;
        let units = ids.map(|id| self.parameter(id).to_unit(self.value(id)));
        let shape = Envelope {
            level,
            ..Envelope::adsr(units, 419., 76., release)
        };
        let drawing = shape
            .drawing(dim)
            .id(("envelope", ids[0] as usize))
            .role(gpui::Role::Group)
            .aria_label(name)
            .debug_selector(move || {
                format!("envelope-{}-{}", ids[0], if dim { "dim" } else { "on" })
            })
            .children(self.envelope_handles(shape, ids, None, theme::accent()));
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
            } else if let Some(editor) = self.editor(id) {
                row = row.child(cell.child(editor));
            } else {
                let p = self.parameter(id);
                cell = cell
                    .child(letter)
                    .child(short(p, self.value(id)))
                    .children(self.mark(id))
                    .cursor(CursorStyle::ResizeUpDown)
                    .rounded(px(4.));
                row = row.child(self.knob(cell, id).hover(|s| s.bg(theme::control_hover())));
            }
        }
        frame
            .rounded(px(7.))
            .bg(theme::card())
            .child(
                area(10., 6., 140., 18.)
                    .text_color(theme::text_dim())
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                area(8., top, 419., 102.)
                    .flex()
                    .flex_col()
                    .font_features(widgets::even_digits())
                    .child(drawing)
                    .child(row),
            )
    }
}

impl widgets::parameters::Handle for Grip {
    fn key(&self) -> String {
        (*self).key()
    }
    fn ids(&self) -> &[u16] {
        self.knobs()
    }
    fn drag(&self) -> Box<widgets::parameters::Movement> {
        let mut grip = *self;
        Box::new(move |p, _, distance, held| grip.moved(distance, p, held))
    }
}
