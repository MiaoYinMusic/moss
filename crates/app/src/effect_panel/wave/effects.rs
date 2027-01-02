//! The seven effects after the voices: a tile for each, in the order in which the sound goes through
//! them, and all of the open one. The tiles change places by hand and with the keys.

use super::*;
use crate::widgets::editor_paint::label;
use gpui::PathBuilder;
use moss_effects::{EqChannels, EqCurve, compressor_curve};

/// How many beats a note of a synced delay lasts, by its place in the menu.
fn beats(note: usize) -> f64 {
    (1 << (note / 3)) as f64 / 16. * [2. / 3., 1., 1.5][note % 3]
}

/// An effect as the window has it. Its switch is `id`, and its place among the others `id + 1`.
struct Shown {
    id: u16,
    /// Beside its name.
    fields: &'static [u16],
    /// Below its picture.
    knobs: &'static [u16],
}

const DRIVE: usize = 0;
const CHORUS: usize = 1;
const PHASER: usize = 2;
const EQ: usize = 3;
const COMPRESSOR: usize = 4;
const DELAY: usize = 5;
const SHOWN: [Shown; 7] = [
    Shown {
        id: 6000,
        fields: &[6002],
        knobs: &[6003, 6004, 6005],
    },
    Shown {
        id: 6100,
        fields: &[],
        knobs: &[6102, 6103, 6104, 6106, 6105],
    },
    Shown {
        id: 6200,
        fields: &[],
        knobs: &[6202, 6203, 6204, 6205, 6206],
    },
    Shown {
        id: 6500,
        fields: &[],
        knobs: &[6502, 6503, 6504, 6505, 6506, 6507],
    },
    Shown {
        id: 6600,
        fields: &[],
        knobs: &[6602, 6603, 6604, 6605, 6606, 6607],
    },
    Shown {
        id: 6300,
        fields: &[6302, 6303, 6306],
        knobs: &[6304, 6305, 6307, 6308, 6309],
    },
    Shown {
        id: 6400,
        fields: &[6402],
        knobs: &[6403, 6404, 6405, 6406, 6407, 6408],
    },
];
/// The knobs of the mixer’s EQ and Compressor that these have, so that their curves are the same.
const TWINS: [(u16, u16); 11] = [
    (201, 6502),
    (202, 6503),
    (401, 6504),
    (402, 6505),
    (701, 6506),
    (702, 6507),
    (0, 6602),
    (1, 6603),
    (3, 6604),
    (4, 6605),
    (6, 6606),
];

/// The card of the open one, and its picture.
pub(super) const CARD: Frame = (12., 272., 1040., 388.);
pub(super) const PICTURE: Frame = (24., 318., 1016., 186.);

/// From one tile to the next.
const STEP: f32 = 149.72;

/// The tile at a place, counted from the left.
pub(super) fn tile(place: usize) -> Frame {
    (12. + STEP * place as f32, 164., 141.7, 100.)
}

/// The picture on it.
pub(super) fn picture(place: usize) -> Frame {
    let (x, y, ..) = tile(place);
    (x + 8., y + 37., 125.7, 55.)
}

/// An effect that a hand takes to another place.
pub(in crate::effect_panel) struct Moved {
    effect: usize,
    from: Pos,
    /// Where it is now, once the hand has moved.
    to: Option<usize>,
}

/// The effects in the order of their places.
pub(super) fn order(values: &BTreeMap<u16, f64>) -> Vec<usize> {
    let place = |effect: &usize| values.get(&(SHOWN[*effect].id + 1)).copied();
    let mut all: Vec<_> = (0..SHOWN.len()).collect();
    all.sort_by(|a, b| {
        let places = [a, b].map(|effect| place(effect).unwrap_or_default());
        places[0]
            .total_cmp(&places[1])
            .then(SHOWN[*a].id.cmp(&SHOWN[*b].id))
    });
    all
}

impl Panel {
    /// As they are shown, also while a hand holds one.
    fn effects_in_order(&self, cx: &App) -> Vec<usize> {
        let mut all = order(self.parameters.read(cx).values());
        if let Some(Moved {
            effect,
            to: Some(to),
            ..
        }) = self.moved
        {
            all.retain(|it| *it != effect);
            all.insert(to.min(all.len()), effect);
        }
        all
    }

    /// The pictures lie where the tiles are.
    pub(super) fn with_moved(&self, values: &mut BTreeMap<u16, f64>, cx: &App) {
        if self.moved.is_some() {
            for (n, effect) in self.effects_in_order(cx).into_iter().enumerate() {
                values.insert(SHOWN[effect].id + 1, n as f64);
            }
        }
    }

    /// Nothing comes of it. Returns false if no hand holds an effect.
    pub(in crate::effect_panel) fn put_effect_back(&mut self, cx: &mut Context<Self>) -> bool {
        let was_held = self.moved.take().is_some();
        self.follow(cx);
        cx.notify();
        was_held
    }

    fn move_effect(&mut self, effect: usize, place: usize, cx: &mut Context<Self>) {
        cx.emit(PanelEvent::MoveEffect {
            slot: self.data.slot,
            effect: parameter(SHOWN[effect].id).group,
            place,
        });
    }

    fn carry_effect(&mut self, event: Option<&gpui::MouseMoveEvent>, cx: &mut Context<Self>) {
        let Some(moved) = &mut self.moved else { return };
        match event {
            Some(event) => {
                let way = event.position - moved.from;
                if moved.to.is_none() && way.x.abs() < px(5.) {
                    return;
                }
                let rings = self.rings.as_ref();
                let corner = rings.map_or(px(0.), |rings| rings.read(cx).origin.get().x);
                let place = (f32::from(event.position.x - corner) - tile(0).0) / STEP;
                moved.to = Some(place.clamp(0., (SHOWN.len() - 1) as f32) as usize);
            }
            None => {
                let effect = moved.effect;
                let to = moved.to.take();
                let now = order(self.parameters.read(cx).values());
                self.moved = None;
                if let Some(to) = to.filter(|to| now[*to] != effect) {
                    self.move_effect(effect, to, cx);
                }
            }
        }
        self.follow(cx);
        cx.notify();
    }

    /// Returns false for a key that does nothing here.
    pub(super) fn effect_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = &event.keystroke;
        let back = match key.key.as_str() {
            "left" => true,
            "right" => false,
            _ => return false,
        };
        let is_move = key.modifiers.alt;
        if key.modifiers.modified() && key.modifiers != gpui::Modifiers::alt() {
            return false;
        }
        let all = self.effects_in_order(cx);
        let open = self.wave.effect;
        let place = all.iter().position(|it| *it == open).unwrap_or(0);
        let next = match back {
            true => place.checked_sub(1),
            false => Some(place + 1).filter(|next| *next < all.len()),
        };
        match next {
            Some(next) if is_move => self.move_effect(open, next, cx),
            Some(next) => self.open_effect(all[next], cx),
            None => {}
        }
        true
    }

    fn open_effect(&mut self, effect: usize, cx: &mut Context<Self>) {
        if self.wave.effect != effect {
            let open = Open {
                effect,
                ..self.wave
            };
            self.go(open, cx);
        }
    }

    pub(super) fn effects(&self, body: Div, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let open = &SHOWN[self.wave.effect];
        let order = self.effects_in_order(cx);
        let tiles = order.iter().enumerate();
        let tiles = tiles.map(|(place, effect)| self.effect_tile(place, *effect, cx));
        let name = group_of(open.id);
        let title = area(14., 9., 700., 26.).flex().items_center().gap(px(10.));
        let title = title.child(heading(name).text_size(px(14.)));
        let title = title.children(open.fields.iter().map(|&id| {
            let is_switch = parameter(id).kind == Kind::Switch;
            let about = (!is_switch).then(|| {
                let name = div().flex_none().ml(px(8.)).text_color(theme::text_dim());
                name.child(name_of(parameter(id)))
            });
            let control = div().w(px(if is_switch { 104. } else { 112. })).h(px(24.));
            let control = control.flex_none().child(face::field(params, id));
            // A note has no use for the time in milliseconds, and the other way round.
            let waits = id == 6303 && params.value(6302) == 0.;
            let field = div().flex().items_center().gap(px(8.));
            let field = field.children(about).child(control);
            field.when(waits, |d| d.opacity(0.4))
        }));
        let width = PICTURE.2 / open.knobs.len() as f32;
        let knobs = open.knobs.iter().enumerate().map(|(n, &id)| {
            let waits = id == 6304 && params.value(6302) != 0.;
            let cell = area(12. + width * n as f32, 240., width, 138.);
            let cell = cell.when(waits, |d| d.opacity(0.4));
            let is_moved = self
                .data
                .wave
                .modulations
                .iter()
                .any(|m| TARGETS[m.target] == id);
            cell.child(face::knob(params, id, look::Ring::Large, 78., !is_moved))
        });
        let page = card(CARD, name).child(title).children(knobs);
        let mover = self.moved.as_ref().map(|_| {
            let panel = cx.weak_entity();
            let follow = move |_: Rect, (), w: &mut Window, _: &mut App| {
                w.set_window_cursor_style(CursorStyle::ClosedHand);
                widgets::follow_drag(w, move |event, _, cx| {
                    let carry = |p: &mut Self, cx: &mut Context<Self>| p.carry_effect(event, cx);
                    panel.update(cx, carry).ok();
                });
            };
            canvas(|_, _, _| (), follow).absolute()
        });
        body.child(page).children(tiles).children(mover)
    }

    fn effect_tile(&self, place: usize, effect: usize, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let id = SHOWN[effect].id;
        let name = group_of(id);
        let is_open = self.wave.effect == effect;
        let is_on = params.value(id) != 0.;
        let color = match (is_open, is_on) {
            (true, _) => look::signal(!params.is_off(), look::LIT),
            (_, true) => theme::text(),
            _ => theme::text_dim(),
        };
        let face = div()
            .rounded(px(7.))
            .border_1()
            .border_color(match is_open {
                true => look::signal(!params.is_off(), look::GREEN),
                false => gpui::transparent_black(),
            })
            .cursor_pointer()
            .child(area(9., 12., 7., 12.).child(modulation::dots(theme::text_dim())))
            .child(area(23., 10., 84., 16.).child(heading(name).truncate().text_color(color)));
        let is_behind = |held: u16| held != id && held / 100 == id / 100;
        let has_hand = !is_open && self.hands_of_others().any(is_behind);
        let dot = div()
            .absolute()
            .top(px(3.))
            .right(px(3.))
            .child(look::hand_dot());
        let face = face.children(has_hand.then_some(dot));
        let text = format!("wave-effect-{id}");
        let button = look::say_hand(named(face, text, name), has_hand)
            .role(gpui::Role::Tab)
            .aria_selected(is_open)
            .hover(lit_softly)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                    p.open_effect(effect, cx);
                    p.moved = Some(Moved {
                        effect,
                        from: e.position,
                        to: None,
                    });
                    cx.notify();
                }),
            );
        // The switch is no part of the tile, because a press on it opens nothing.
        placed(tile(place))
            .child(button)
            .child(area(112., 7., 22., 22.).child(face::power(params, id)))
    }

    /// What the tile of the first page says: the last two that are on.
    pub(super) fn effects_said(&self, params: &Parameters) -> [String; 2] {
        let on = order(params.values()).into_iter().rev();
        let mut on = on.filter(|effect| params.value(SHOWN[*effect].id) != 0.);
        let mut line = || {
            let effect = &SHOWN[on.next()?];
            let mix = effect
                .knobs
                .iter()
                .rfind(|id| parameter(**id).name == "Mix");
            let name = group_of(effect.id);
            Some(match mix {
                Some(id) => format!("{name} {}", said(params, *id)),
                None => name.to_owned(),
            })
        };
        let (last, before) = (line(), line());
        match (before, last) {
            (Some(before), Some(last)) => [before, last],
            (None, Some(last)) => [last, String::new()],
            _ => [t!("Off").into(), String::new()],
        }
    }
}

/// The height of a line for so many decibels, from 0 at the top to 1.
fn down(db: f64, top: f64, bottom: f64) -> f32 {
    ((top - db) / (top - bottom)).clamp(0., 1.) as f32
}

/// The frequencies from the left to the right.
fn hertz(x: f32) -> f64 {
    20. * 1000_f64.powf(x.into())
}

/// Where [`hertz`] has a frequency.
fn across(hertz: f64) -> f32 {
    ((hertz / 20.).log10() / 3.) as f32
}

/// One cycle from 0 to 1.
fn sine(x: f32) -> f32 {
    (std::f32::consts::TAU * x).sin()
}

impl Live {
    /// The effect on the tile at this place, or the last one that is on.
    pub(super) fn effect_at(&self, place: usize) -> usize {
        order(&self.values)[place]
    }

    pub(super) fn last_effect(&self) -> Option<usize> {
        let mut all = order(&self.values).into_iter().rev();
        all.find(|effect| self.is_on(SHOWN[*effect].id))
    }

    /// What an effect does to the sound, as it is heard.
    pub(super) fn effect(
        &mut self,
        picture: Picture,
        effect: usize,
        b: Rect,
        w: &mut Window,
        cx: &mut App,
    ) {
        let shown = &SHOWN[effect];
        let ids = shown.fields.iter().chain(shown.knobs);
        let is_on = self.is_on(shown.id);
        let is_large = matches!(picture, Picture::Effect(_));
        let mut of: Vec<_> = ids.map(|id| self.heard(*id)).collect();
        of.extend([effect as f64, f64::from(u8::from(is_on))]);
        self.keep((picture, true), b, of, w, |live| {
            live.effect_shapes(effect, is_on, is_large, b)
        });
        if effect == EQ {
            for (x, y) in self.eq_dots() {
                let at = b.origin + point(b.size.width * x, b.size.height * y);
                let color = if is_on {
                    theme::accent()
                } else {
                    theme::text_dim()
                };
                dot(w, at, if is_large { 4. } else { 2.5 }, color);
            }
        }
        if is_large {
            for (x, text) in self.marks(effect) {
                let x = b.left() + b.size.width * x;
                label(w, cx, text, x, b.bottom() - px(11.), theme::text_dim());
            }
        }
    }

    /// Where the shelves and the bell of the EQ stand in its picture.
    pub(super) fn eq_dots(&self) -> [(f32, f32); 3] {
        [(6502, 6503), (6504, 6505), (6506, 6507)]
            .map(|(at, gain)| (across(self.heard(at)), down(self.heard(gain), 26., -26.)))
    }

    /// Below the large picture.
    fn marks(&self, effect: usize) -> Vec<(f32, String)> {
        let said = |id| value_of(parameter(id), self.heard(id));
        let frequencies = || {
            let all = [
                (50., "50"),
                (100., "100"),
                (500., "500"),
                (1000., "1k"),
                (5000., "5k"),
            ];
            let all = all.into_iter().chain([(10000., "10k")]);
            all.map(|(hz, text)| (across(hz), text.into())).collect()
        };
        match effect {
            PHASER | EQ => frequencies(),
            DELAY => {
                let step = if self.is_on(6302) { 6303 } else { 6304 };
                vec![(ECHO, said(step))]
            }
            DRIVE | CHORUS | COMPRESSOR => Vec::new(),
            _ => {
                let [from, to] = self.tail();
                vec![(0.02, said(6405)), ((from + to) * 0.5, said(6404))]
            }
        }
    }

    /// Where the reverb begins and ends in its picture.
    fn tail(&self) -> [f32; 2] {
        let unit = |id| parameter(id).to_unit(self.heard(id)) as f32;
        let from = 0.03 + 0.2 * unit(6405);
        [from, from + (0.98 - from) * (0.25 + 0.75 * unit(6404))]
    }

    /// The line that says most about an effect: its height, from 0 at the top, along its picture. A
    /// Delay and a Reverb have none.
    pub(super) fn effect_line(&self, effect: usize) -> Option<Box<dyn Fn(f32) -> f32 + '_>> {
        let mix = |id| self.heard(id) as f32 * 0.01;
        Some(match effect {
            DRIVE => {
                let gain = 10_f32.powf(self.heard(6003) as f32 / 20.);
                let kind = self.set(6002) as usize;
                let wet = mix(6005);
                Box::new(move |x| {
                    let loud = sine(x) * gain;
                    let driven = match kind {
                        0 => loud / (1. + loud * loud).sqrt(),
                        1 => loud.clamp(-1., 1.),
                        // The synth takes half the decibels to fold.
                        _ => (sine(x) * gain.sqrt() * std::f32::consts::FRAC_PI_2).sin(),
                    };
                    0.5 - 0.36 * (sine(x) * (1. - wet) + driven * wet)
                })
            }
            // One that comes from behind and one that goes there: each voice swings around its place.
            CHORUS => {
                let depth = 0.09 * mix(6103);
                Box::new(move |x| {
                    let swing = (std::f32::consts::TAU * (x + 0.1)).cos();
                    0.5 - 0.34 * sine(x - 0.08 - depth * swing)
                })
            }
            PHASER => {
                let (center, wet) = (self.heard(6204), self.heard(6206) * 0.01);
                let back = 0.95 * self.heard(6205) * 0.01;
                Box::new(move |x| {
                    // Six filters turn the sound by so much, and some of it comes back.
                    let (im, re) = (-12. * (hertz(x) / center).atan()).sin_cos();
                    let (down_re, down_im) = (1. - back * re, -back * im);
                    let size = down_re * down_re + down_im * down_im;
                    let turned = (
                        (re * down_re + im * down_im) / size,
                        (im * down_re - re * down_im) / size,
                    );
                    let (re, im) = (1. - wet + wet * turned.0, wet * turned.1);
                    down(10. * (re * re + im * im).max(1e-6).log10(), 15., -30.)
                })
            }
            EQ => {
                let curve = EqCurve::new(|id| self.twin(EQ, id), 48000.);
                Box::new(move |x| down(curve.sum(EqChannels::Stereo, hertz(x)), 26., -26.))
            }
            COMPRESSOR => {
                let wet = self.heard(6607) * 0.01;
                let loud = |db: f64| 10_f64.powf(db / 20.);
                Box::new(move |x| {
                    let twin = |id| self.twin(COMPRESSOR, id);
                    let input = 60. * f64::from(x) - 60.;
                    let pressed = compressor_curve(&twin, input);
                    let both = loud(input) * (1. - wet) + loud(pressed) * wet;
                    down(20. * both.log10(), 3., -62.)
                })
            }
            _ => return None,
        })
    }

    fn effect_shapes(&self, effect: usize, is_on: bool, is_large: bool, b: Rect) -> Vec<Shape> {
        let (width, height) = (b.size.width, b.size.height);
        let at = |x: f32, y: f32| b.origin + point(width * x, height * y);
        let color = match is_on {
            true => theme::accent(),
            false => theme::text_dim(),
        };
        let dim = theme::text_dim().opacity(0.6);
        let thick = if is_large { 2.2 } else { 1.6 };
        let mut shapes: Vec<Shape> = Vec::new();
        for n in 1..6 {
            let x = n as f32 / 6.;
            shapes.extend(straight(&[at(x, 0.), at(x, 1.)], 1., theme::grid_beat()));
        }
        shapes.extend(straight(&[at(0., 0.5), at(1., 0.5)], 1., theme::grid_bar()));
        let steps = if is_large { 320 } else { 64 };
        let points = |f: &dyn Fn(f32) -> f32| -> Vec<Pos> {
            let xs = (0..=steps).map(|i| i as f32 / steps as f32);
            xs.map(|x| at(x, f(x))).collect()
        };
        // What comes in.
        match effect {
            DRIVE | CHORUS => {
                let high = if effect == DRIVE { 0.36 } else { 0.34 };
                let still = points(&|x| 0.5 - high * sine(x));
                shapes.extend(curve(&still, 1.3, dim));
            }
            COMPRESSOR => {
                let still = [at(0., down(-60., 3., -62.)), at(1., down(0., 3., -62.))];
                shapes.extend(straight(&still, 1.3, dim));
            }
            _ => {}
        }
        match self.effect_line(effect) {
            Some(line) => {
                let points = points(&line);
                if effect == EQ && is_large {
                    shapes.extend(below(&points, at(0., 0.5).y, color.opacity(0.12)));
                }
                if effect == CHORUS {
                    // The other voice is later, and swings to the other side.
                    let depth = 0.09 * self.heard(6103) as f32 * 0.01;
                    let other = |x: f32| {
                        let swing = (std::f32::consts::TAU * (x + 0.1)).cos();
                        0.5 - 0.34 * sine(x - 0.16 + depth * swing)
                    };
                    let xs = (0..=steps).map(|i| i as f32 / steps as f32);
                    let other: Vec<_> = xs.map(|x| at(x, other(x))).collect();
                    shapes.extend(curve(&other, thick, color.opacity(0.6)));
                }
                shapes.extend(straight(&points, thick, color));
            }
            None if effect == DELAY => shapes.extend(self.echoes(b, color)),
            None => shapes.extend(self.reverb(b, color, is_large)),
        }
        shapes
    }

    /// What the effect of the mixer would have in this place.
    fn twin(&self, effect: usize, id: u16) -> f64 {
        let twins = match effect {
            EQ => &TWINS[..6],
            _ => &TWINS[6..],
        };
        let own = twins.iter().find(|twin| twin.0 == id);
        let kind = if effect == EQ {
            Effect::Eq
        } else {
            Effect::Compressor
        };
        let usual = || kind.parameter(id).map_or(0., |knob| knob.default);
        own.map_or_else(usual, |twin| self.heard(twin.1))
    }

    fn echoes(&self, b: Rect, color: Hsla) -> Vec<Shape> {
        let bar = |x: f32, level: f32, color: Hsla| {
            let wide = b.size.width * 0.014;
            let (x, base) = (
                b.left() + b.size.width * x,
                b.bottom() - b.size.height * 0.16,
            );
            let top = base - b.size.height * 0.68 * level;
            let mut path = PathBuilder::fill();
            path.move_to(point(x, base));
            for (x, y) in [(x, top), (x + wide, top), (x + wide, base)] {
                path.line_to(point(x, y));
            }
            path.close();
            Some((path.build().ok()?, color.into()))
        };
        // A step is as wide as its time, but never so narrow or so wide that nothing is left to see.
        let step = match self.is_on(6302) {
            true => beats(self.set(6303) as usize),
            false => self.heard(6304) / 500.,
        };
        let step = ECHO * (step as f32).clamp(0.25, 2.);
        let feedback = (self.heard(6305) * 0.01).min(1.) as f32;
        let mix = (self.heard(6309) * 0.01) as f32;
        let mut shapes: Vec<Shape> = bar(0.02, 1. - 0.5 * mix, theme::text_dim())
            .into_iter()
            .collect();
        let mut level = mix.sqrt();
        for n in 1..64 {
            let x = 0.02 + step * n as f32;
            if x > 0.98 || level < 0.01 {
                break;
            }
            // The other side has another colour.
            let is_far = self.is_on(6306) && n % 2 == 0;
            let color = if is_far { theme::text() } else { color };
            shapes.extend(bar(x, level, color));
            level *= feedback;
        }
        shapes
    }

    fn reverb(&self, b: Rect, color: Hsla, is_large: bool) -> Vec<Shape> {
        const PARTS: usize = 12;
        let [from, to] = self.tail();
        let count = if is_large { 20 } else { 5 };
        let (middle, half) = (if is_large { 0.44 } else { 0.5 }, 0.38);
        let wet = (self.heard(6408) as f32 * 0.01).sqrt();
        let at = |x: f32, y: f32| b.origin + point(b.size.width * x, b.size.height * y);
        let loud = |way: f32| half * (0.15 + 0.85 * wet) * (1. - way).powf(1.3);
        let mut shapes = Vec::new();
        for part in 0..PARTS {
            let mut path = PathBuilder::fill();
            for n in 0..count {
                let number = part * count + n;
                let way = (number as f32 + 0.5) / (PARTS * count) as f32;
                let x = from + (to - from) * way;
                let wide = 0.55 * (to - from) / (PARTS * count) as f32;
                let high = loud(way) * (0.5 + 0.5 * ((number * 31 % 79) as f32 / 79.));
                path.move_to(at(x, middle - high));
                for (x, y) in [(x + wide, -high), (x + wide, high), (x, high)] {
                    path.line_to(at(x, middle + y));
                }
                path.close();
            }
            let old = part as f32 / PARTS as f32;
            let color = color.opacity(1. - 0.6 * old);
            shapes.extend(path.build().ok().map(|path| (path, color.into())));
        }
        let direct = [at(0.02, middle - half), at(0.02, middle + half)];
        shapes.extend(straight(&direct, 1.5, theme::text_dim()));
        if is_large {
            for side in [-1., 1.] {
                let edge = |i: usize| {
                    let way = i as f32 / 60.;
                    at(from + (to - from) * way, middle + side * loud(way))
                };
                let edge: Vec<_> = (0..=60).map(edge).collect();
                shapes.extend(curve(&edge, 1.2, color.opacity(0.5)));
            }
        }
        shapes
    }
}

/// How wide a step of the delay is in its picture, for a quarter note or half a second.
const ECHO: f32 = 0.16;
