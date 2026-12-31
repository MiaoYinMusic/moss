//! The pictures of the Drums: the shapes on the pads and the strike of the one that is chosen.

use super::heard::Heard;
use super::shapes::{self, Numbers, Outline, Plan, Strike};
use super::*;
use crate::widgets::even_digits;
use drawing::{Shape, below, filled, rounded, straight};
use family::live::{Alive, Job, Made, News, Picture, Wants};
use gpui::{Background, Hsla, linear_color_stop, linear_gradient};
use moss_project_session::drums::{velocity_gain, velocity_tone};
use moss_ui_kit::parameters::ms;
use parts::look::{GOLD, GREEN, signal};
use parts::over::Card;
use parts::reduction;
use parts::tiles::Tile;
use sketch::{Ink, Sketch};
use std::rc::Rc;

pub(super) const PALE: u32 = 0xc1f49a; // The line of the front layer, and the value at its name.
const FRONT: [u32; 2] = [0x35512f, 0x1b2c1c]; // Below the line of the front layer.
const FRONT_OFF: [u32; 2] = [0x3b3f41, 0x1e2122]; // The same while the Drums are bypassed.
const SOFTER: [u32; 2] = [0xa3dd75, 0x479f86]; // Softer hits, from the first to the last.
const STRIKE: [u32; 2] = [0x489a85, 0x51b79f]; // The surface and the edge of this layer.
const NOISE: [u32; 2] = [0x429462, 0x5ac787]; // Of any other one behind the front.
const PITCH: u32 = 0xc6cfcd;
const AXIS: u32 = 0x5a6160;
const TICK: u32 = 0x757c79;

/// The scales of the strike: seconds, and semitones above and below the pitch where it rests.
pub(super) const TIME: &str = "time";
const ABOVE: &str = "above";
const UNDER: &str = "under";
pub(super) const SPAN: [&str; 2] = [ABOVE, UNDER];
/// How many seconds a percent of Decay is. While a hand pulls it, each new wave says it a little
/// differently.
pub(super) const OF_DECAY: &str = "decay";

/// How wide the axis of the strike is, and how far from the left side of its frame it begins.
pub(super) const WIDE: f32 = 400.;
pub(super) const LEFT: f32 = 20.;
/// So many softer hits lie behind the front layer.
const SOFTER_HITS: usize = 12;

/// The strike with the names around it. Its heights are those of the stage.
pub(super) fn strike_at(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 434., y, w - 434., h)
}

/// What moves in the window of the Drums.
#[derive(Default)]
pub(super) struct Beat {
    pub strike: Option<Rc<Strike>>,
    /// The shape of the sound on each pad, and the numbers that it was made of.
    pads: [Option<(Numbers, Rc<Outline>)>; PADS.len()],
    /// How often each of them has come, and the strike as the last one. A picture knows a new one
    /// by it.
    pub times: [usize; PADS.len() + 1],
    pub heard: Heard,
    /// The line of the card that somebody tries before it closes, and what it turns.
    pub tried: Option<(usize, Numbers)>,
    /// The shapes for the lines of the card that was open last, and what they were made of.
    list: Option<(Listed, Vec<Rc<Outline>>)>,
    /// The pad that somebody has copied. Its numbers are read when he pastes it.
    pub copied: Option<usize>,
    /// The pad below a hand that carries another one.
    pub target: Option<usize>,
}

/// The chosen pad and its numbers, or no numbers for the pads of the kits.
type Listed = (usize, Numbers);

/// What comes back from behind the window.
enum Ready {
    Strike(Strike),
    Pads(Vec<(usize, Numbers, Outline)>),
    List(Listed, Vec<Outline>),
}

/// How much of the sound of a pad gets into the room, from 0.
pub(super) fn room_gain(values: &BTreeMap<u16, f64>, pad: usize) -> f64 {
    let sent = values[&knobs_of_pad(pad)[Of::Room as usize]];
    sent * 0.01 * shapes::gain(values[&ROOM_LEVEL])
}

impl Beat {
    /// How often a strike has come.
    pub fn strikes(&self) -> usize {
        self.times[PADS.len()]
    }

    /// The strike of the chosen pad, unless that one is still being made or there is no room for
    /// it, and where its parts are.
    pub fn seen(&self, shown: &Shown, layout: Layout) -> Option<(&Rc<Strike>, Plan)> {
        let low = is_low(layout);
        let strike = self.strike.as_ref();
        let strike = strike.filter(|_| !low || shown.open.page != MIX)?;
        // While a hand pulls its name down to 0, the room keeps its place.
        let mut both = [Some(shown.values), shown.before].into_iter().flatten();
        let has_room = both.any(|values| room_gain(values, strike.pad) > 0.);
        let span = SPAN.map(|name| shown.scale(name)).iter().sum();
        Some((strike, Plan::new(strike, span, has_room, low)))
    }

    /// One hears nothing of this pad, so there is only the axis.
    pub fn is_off(strike: &Strike, shown: &Shown) -> bool {
        let level = knobs_of_pad(strike.pad)[Of::Level as usize];
        strike.layers.is_empty() || shown.values[&level] <= shapes::OFF
    }

    fn strike_picture(&self, shown: &Shown, layout: Layout) -> Picture {
        let at = strike_at(layout);
        let scale = |name| shown.scale(name);
        let Some((strike, plan)) = self.seen(shown, layout) else {
            return Picture {
                at,
                of: Vec::new(),
                draw: Box::new(|_| Vec::new()),
            };
        };
        let ids = knobs_of_pad(strike.pad);
        let value = |of: Of| shown.values[&ids[of as usize]];
        let layers = [Of::Body, Of::Strike, Of::Noise];
        let heights = layers.map(|of| (of, height_of(shown, strike.pad, of)));
        let touch = [Of::Velocity, Of::VelTone].map(value);
        let room = [ROOM_DECAY, ROOM_GATE].map(|id| shown.values[&id]);
        let scene = Scene {
            strike: strike.clone(),
            plan,
            seen: scale(TIME).into(),
            span: SPAN.map(scale),
            heights,
            touch,
            room: [room_gain(shown.values, strike.pad), room[0], room[1]],
            is_off: Self::is_off(strike, shown),
            on: shown.is_on,
        };
        let mut of = vec![
            f64::from(u8::from(scene.is_off)),
            self.strikes() as f64,
            scene.seen,
            layout.height.into(),
        ];
        of.extend(scene.span.map(f64::from));
        of.extend(heights.map(|(_, height)| f64::from(height)));
        of.extend(touch);
        of.extend(scene.room);
        Picture {
            at,
            of,
            draw: Box::new(move |b| scene.shapes(b)),
        }
    }

    /// Where the strike is just now, over the height of its front layer.
    fn playhead(&self, shown: &Shown, layout: Layout) -> Picture {
        let line = || {
            let at = self.heard.at.filter(|_| shown.is_on)?;
            let (strike, plan) = self.seen(shown, layout)?;
            let x = WIDE * at / shown.scale(TIME);
            let (middle, half) = plan.front;
            let half = half * height_of(shown, strike.pad, strike.layers.first()?.of);
            (x <= WIDE).then_some([LEFT + x, middle - half, middle + half])
        };
        let line = line();
        Picture {
            at: strike_at(layout),
            of: line.into_iter().flatten().map(f64::from).collect(),
            draw: Box::new(move |b| {
                let line = line.into_iter().flat_map(|[x, top, foot]| {
                    let ends = [top, foot].map(|y| b.origin + point(px(x), px(y)));
                    let dark = Hsla::from(rgb(0x0e1210)).opacity(0.8);
                    [
                        straight(&ends, 3.6, dark),
                        straight(&ends, 1.2, rgb(0xffffff)),
                    ]
                });
                line.flatten().collect()
            }),
        }
    }

    /// How hard the chosen pad was hit, green while that is new.
    fn velocity(&self, shown: &Shown) -> Option<(u8, Hsla)> {
        let pad = chosen(shown.open);
        let velocity = Some(self.heard.velocities[pad]).filter(|velocity| *velocity > 0)?;
        let is_new = self.heard.light(pad, shown) > 0.;
        let color = if is_new { PALE } else { look::DIM };
        Some((velocity, rgb(color).into()))
    }

    fn velocity_picture(&self, shown: &Shown, layout: Layout) -> Picture {
        let velocity = self.velocity(shown);
        let of = velocity.map(|(velocity, color)| [velocity.into(), color.l.into()]);
        Picture {
            at: (794., head_at(layout) + 7., 51., 10.),
            of: of.into_iter().flatten().collect(),
            draw: Box::new(move |b| {
                let Some((velocity, color)) = velocity else {
                    return Vec::new();
                };
                let lit = (f32::from(velocity) / 127. * 13.).ceil();
                let bar = |n: u8| {
                    let at = b.origin + point(px(4. * f32::from(n)), px(0.));
                    let is_lit = f32::from(n) < lit;
                    let color = if is_lit { color } else { rgb(AXIS).into() };
                    rounded(Rect::new(at, size(px(3.), px(10.))), px(1.), color)
                };
                (0..13).filter_map(bar).collect()
            }),
        }
    }

    /// The times below the strike, and its pitch.
    fn words_of_strike(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let Some((strike, plan)) = self.seen(shown, layout) else {
            return Vec::new();
        };
        let scale = |name| shown.scale(name);
        let seen = scale(TIME).into();
        let (x, y, ..) = strike_at(layout);
        let (x, axis) = (x + LEFT, y + plan.axis);
        let mut words: Vec<_> = shapes::ticks(seen)
            .into_iter()
            .map(|at| {
                let at_end = at / seen > 0.99;
                let word = dim().child(tick(at, seen));
                let left = x + WIDE * (at / seen) as f32;
                let left = match () {
                    () if at == 0. => left,
                    () if at_end => left - 60.,
                    () => left - 30.,
                };
                let word = match () {
                    () if at == 0. => word,
                    () if at_end => word.text_right(),
                    () => word.text_center(),
                };
                ((left, axis + 9., 60., 16.), word)
            })
            .collect();
        if Self::is_off(strike, shown) {
            let middle = plan.axis * 0.5;
            let word = dim().text_size(px(12.)).text_center().child(t!("Off"));
            let word = word.debug_selector(|| "strike-is-off".into());
            words.push(((x, y + middle, WIDE, 16.), word));
            return words;
        }
        if let Some((place, hertz)) = pitch_at_rest(strike, &plan, seen, SPAN.map(scale)) {
            let word = dim().text_color(rgb(look::INK)).child(hertz);
            words.push(((x + place.0 + 10., y + place.1 - 8., 60., 16.), word));
        }
        words
    }

    /// The shapes for the lines of this card.
    pub fn listed(&self, is_kits: bool) -> Option<&[Rc<Outline>]> {
        let ((_, numbers), shapes) = self.list.as_ref()?;
        (numbers.is_empty() == is_kits).then_some(shapes)
    }

    /// Those for the open card, after all that one sees without it.
    fn list_ahead(&self, shown: &Shown) -> Option<Job> {
        let new = sounds::listed(shown.card?, shown.values, chosen(shown.open));
        if self.list.as_ref().is_some_and(|(old, _)| *old == new) {
            return None;
        }
        let (pad, numbers) = &new;
        let mut of = vec![-2., *pad as f64];
        of.extend(numbers.iter().map(|(_, value)| value));
        Some(Job {
            about: 0,
            of,
            make: Box::new(move || {
                let shapes = sounds::shapes_of(&new);
                Box::new(Ready::List(new, shapes))
            }),
        })
    }

    pub fn shape(&self, pad: usize) -> Option<Rc<Outline>> {
        self.pads[pad].as_ref().map(|(_, shape)| shape.clone())
    }
}

/// How high a layer of a pad is, from 0 to 1.
fn height_of(shown: &Shown, pad: usize, of: Of) -> f32 {
    let gain = |of: Of| shapes::gain(shown.values[&knobs_of_pad(pad)[of as usize]]);
    (gain(Of::Level) * gain(of)).sqrt().min(1.) as f32
}

impl Alive for Beat {
    fn hear(&mut self, news: &News, open: Open) -> Wants {
        let strike = self.strike.as_ref();
        let strike = strike.filter(|strike| strike.pad == chosen(open));
        // While it is still being made, nobody knows where it ends.
        let end = strike.map_or(f64::INFINITY, |strike| strike.end());
        Wants::pictures(self.heard.hear(news, open, end))
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let Some(strike) = &self.strike else {
            return Vec::new();
        };
        let [above, under] = strike.span(shown.values);
        let seconds = shapes::axis(strike.end_with(shown.values)) as f32;
        let percent = strike.of_decay().map(|it| (OF_DECAY, it as f32));
        let mut scales = vec![(TIME, seconds), (ABOVE, above), (UNDER, under)];
        scales.extend(percent);
        scales
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let pads = (0..PADS.len()).map(|pad| pads::picture(self, pad, shown, layout));
        let others = [
            self.strike_picture(shown, layout),
            self.playhead(shown, layout),
            self.velocity_picture(shown, layout),
        ];
        pads.chain(others).collect()
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let mut all = pads::words(self, shown, layout);
        if let Some((velocity, color)) = self.velocity(shown) {
            let top = head_at(layout) + 4.;
            let number = dim().text_right().font_features(even_digits());
            let number = number.text_color(color).child(format!("{velocity}"));
            all.push(((851., top, 25., 16.), number));
            let name = dim().text_right().child(t!("Velocity"));
            all.push(((730., top, 58., 16.), name));
        }
        all.extend(self.words_of_strike(shown, layout));
        all
    }

    fn lists(&self) -> Option<(&'static [u16], &'static Card)> {
        Some((&sounds::FIELDS, &sounds::SOUNDS))
    }

    fn tiles(&self, shown: &Shown) -> Option<[Tile; 4]> {
        let id = |of| knob(shown.open, of);
        let sound = sound_of(shown.values, chosen(shown.open));
        let first = match is_used(sound, Of::Sweep) {
            true => Of::Sweep,
            false => Of::Attack,
        };
        Some([
            Tile::new(n!("Layers"), two_layers(sound).map(id)).wide([156., 132.]),
            Tile::new(n!("Shape"), [first, Of::Hold].map(id)).wide([156., 66.]),
            Tile::new(n!("Response"), [Of::Velocity, Of::VelTone].map(id)),
            Tile::new(n!("Room & Vary"), [VARY, ROOM_DECAY]),
        ])
    }

    fn part(&self, shown: &Shown, part: u8, at: Frame, _: bool) -> Picture {
        tiles::picture(self, shown, part, at)
    }

    fn part_of(&self, id: u16, open: Open) -> Option<u8> {
        let parts = [&LAYERS[..], &SHAPE, &RESPONSE];
        let of_pad = parts.map(|part| part.iter().any(|of| knob(open, *of) == id));
        let part = of_pad.into_iter().chain([ROOM_AND_VARY.contains(&id)]);
        part.zip(0..).find_map(|(has, part)| has.then_some(part))
    }

    fn part_says(&self, shown: &Shown, part: u8) -> Option<Div> {
        let reduction = Some(self.heard.reduction).filter(|by| part == 3 && *by > 0.)?;
        let word = dim().absolute().top(px(12.)).right(px(4.));
        let word = word.text_color(signal(shown.is_on, GOLD));
        Some(word.child(reduction::text(Some(reduction), shown.is_on)))
    }

    /// First the strike, because a hand can be on it, and then the pads whose numbers are new.
    fn ahead(&self, shown: &Shown) -> Option<Job> {
        let now = chosen(shown.open);
        let numbers = numbers_of_strike(shown, now);
        let is_new = |strike: &Rc<Strike>| strike.pad != now || strike.numbers != numbers;
        if self.strike.as_ref().is_none_or(is_new) {
            let mut of = vec![now as f64];
            of.extend(numbers.iter().map(|(_, value)| value));
            return Some(Job {
                about: 0,
                of,
                make: Box::new(move || Box::new(Ready::Strike(Strike::new(numbers, now)))),
            });
        }
        let numbers = (0..PADS.len()).map(|pad| (pad, shapes::numbers(shown.values, pad)));
        let is_new = |(pad, numbers): &(usize, Numbers)| {
            let old = self.pads[*pad].as_ref();
            old.is_none_or(|(old, _)| old != numbers)
        };
        let new: Vec<_> = numbers.filter(is_new).collect();
        if new.is_empty() {
            return self.list_ahead(shown);
        }
        let of = new.iter().flat_map(|(pad, numbers)| {
            let values = numbers.iter().map(|(_, value)| *value);
            [-1., *pad as f64].into_iter().chain(values)
        });
        Some(Job {
            about: 0,
            of: of.collect(),
            make: Box::new(move || {
                let shape = |(pad, numbers): (usize, Numbers)| {
                    let shape = shapes::on_a_pad(&numbers, pad);
                    (pad, numbers, shape)
                };
                Box::new(Ready::Pads(new.into_iter().map(shape).collect()))
            }),
        })
    }

    fn arrive(&mut self, made: Made) {
        match *made.downcast().expect("what `ahead` makes") {
            Ready::Strike(strike) => {
                self.strike = Some(strike.into());
                self.times[PADS.len()] += 1;
            }
            Ready::Pads(pads) => {
                for (pad, numbers, shape) in pads {
                    self.pads[pad] = Some((numbers, shape.into()));
                    self.times[pad] += 1;
                }
            }
            Ready::List(of, shapes) => {
                self.list = Some((of, shapes.into_iter().map(Rc::new).collect()));
            }
        }
    }
}

/// A layer that a hand has pulled down to Off keeps its place until the hand lets go.
fn numbers_of_strike(shown: &Shown, pad: usize) -> Numbers {
    let mut numbers = shapes::numbers(shown.values, pad);
    let Some(before) = shown.before else {
        return numbers;
    };
    let layers = [Of::Body, Of::Strike, Of::Noise].map(|of| knobs_of_pad(pad)[of as usize]);
    for (id, value) in &mut numbers {
        if layers.contains(id) && before[id] > shapes::OFF {
            *value = value.max(shapes::OFF + 0.1);
        }
    }
    numbers
}

/// The first two layers that the sound has, for the tile that shows them.
fn two_layers(sound: usize) -> [Of; 2] {
    let mut all = [Of::Body, Of::Strike, Of::Noise, Of::Room].into_iter();
    let mut next = || all.find(|&of| is_used(sound, of));
    // Room is always there, and no sound has only that.
    [next(), next()].map(|of| of.unwrap_or(Of::Room))
}

fn dim() -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(look::DIM))
}

/// From the top of a surface to its foot.
fn shaded([top, foot]: [u32; 2]) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(top), 0.),
        linear_color_stop(rgb(foot), 1.),
    )
}

/// The places of these heights beside each other in this rectangle, up or down from its middle.
pub(super) fn places(heights: &[f32], b: Rect, way: f32) -> Vec<Pos> {
    let last = heights.len().saturating_sub(1).max(1) as f32;
    let half = b.size.height * 0.5 * way;
    let place = |(n, height): (usize, &f32)| {
        let across = b.size.width * (n as f32 / last);
        point(b.left() + across, b.center().y - half * *height)
    };
    heights.iter().enumerate().map(place).collect()
}

/// The whole surface of a band.
pub(super) fn around(heights: &[f32], b: Rect) -> Vec<Pos> {
    let mut all = places(heights, b, 1.);
    all.extend(places(heights, b, -1.).into_iter().rev());
    all
}

/// The first drum of a kit, beside its name in the list.
pub(super) fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let shape = shapes::on_a_pad(&shapes::numbers(values, 0), 0);
    let place = |way: f32| {
        let step = width / shape.heights().len() as f32;
        let place =
            move |(n, it): (usize, &f32)| (step * n as f32, height * (0.5 - 0.46 * way * it));
        shape.heights().iter().enumerate().map(place)
    };
    match shape {
        Outline::Line(_) => Sketch::default().line(place(1.).collect(), 1.2, Ink::Front),
        Outline::Band(_) => {
            let under: Vec<_> = place(-1.).collect();
            let around = place(1.).chain(under.into_iter().rev());
            Sketch::default().surface(around.collect(), Ink::Front)
        }
    }
}

/// All of an axis have the same unit.
fn tick(at: f64, seen: f64) -> String {
    if seen < 0.999 {
        return ms(at * 1000.);
    }
    let length = (at * 100.).round() / 100.;
    t!("{length} s", length)
}

/// Where the line of the pitch ends, and how high the body is there.
fn pitch_at_rest(
    strike: &Strike,
    plan: &Plan,
    seen: f64,
    [above, under]: [f32; 2],
) -> Option<((f32, f32), String)> {
    let [top, foot] = plan.pitch?;
    let rest = foot - under * (foot - top) / (above + under);
    let body = strike.layer(Of::Body)?;
    let x = WIDE * (body.end.min(seen * 0.82) / seen) as f32;
    Some(((x, rest), hertz(body.hertz?)))
}

/// All that the strike is drawn from.
struct Scene {
    strike: Rc<Strike>,
    plan: Plan,
    /// How many seconds the axis has.
    seen: f64,
    /// Semitones above and below the pitch where it rests.
    span: [f32; 2],
    /// How high each layer is, from 0 to 1.
    heights: [(Of, f32); 3],
    /// Vel Range and Vel Tone.
    touch: [f64; 2],
    /// How loud it is, its decay and its gate.
    room: [f64; 3],
    is_off: bool,
    on: bool,
}

impl Scene {
    fn x(&self, at: f64) -> f32 {
        LEFT + WIDE * (at / self.seen) as f32
    }

    fn height(&self, of: Of) -> f32 {
        let height = self.heights.iter().find(|(it, _)| *it == of);
        height.map_or(0., |(_, height)| *height)
    }

    fn color(&self, color: u32) -> Hsla {
        signal(self.on, color)
    }

    /// From the back to the front.
    fn shapes(&self, b: Rect) -> Vec<Shape> {
        if self.is_off {
            return self.axis(b);
        }
        let mut all = Vec::new();
        all.extend(self.pitch(b));
        for &(of, middle, half) in &self.plan.behind {
            all.extend(self.behind(b, of, middle, half).into_iter().flatten());
        }
        all.extend(self.plan.room.into_iter().flat_map(|y| self.room(b, y)));
        all.extend(self.front(b));
        all.extend(self.axis(b));
        all
    }

    fn pitch(&self, b: Rect) -> Option<Shape> {
        let [top, foot] = self.plan.pitch?;
        let body = self.strike.layer(Of::Body)?;
        let end = body.end.min(self.seen * 0.82);
        let [above, under] = self.span;
        let step = (foot - top) / (above + under);
        let place = |n: usize| {
            // A sweep is over soon, so most points are at the beginning.
            let at = end * (n as f64 / 89.).powi(2);
            let y = foot - (body.pitch(at).unwrap_or(0.) as f32 + under) * step;
            b.origin + point(px(self.x(at)), px(y.clamp(top, foot)))
        };
        straight(
            &(0..90).map(place).collect::<Vec<_>>(),
            1.45,
            self.color(PITCH),
        )
    }

    /// A layer that is not in front, always as a surface.
    fn behind(&self, b: Rect, of: Of, middle: f32, half: f32) -> [Option<Shape>; 2] {
        let Some(layer) = self.strike.layer(of) else {
            return [None, None];
        };
        let end = layer.end.min(self.seen);
        let wide = self.x(end) - LEFT;
        let shape = layer.outline(end, (wide.ceil() as usize).clamp(24, 116), false);
        let half = half * self.height(of);
        let at = Rect::new(
            b.origin + point(px(LEFT), px(middle - half)),
            size(px(wide), px(2. * half)),
        );
        let points = around(shape.heights(), at);
        let (color, part) = match of {
            Of::Strike => (STRIKE, 0.72),
            _ => (NOISE, 0.8),
        };
        [
            filled(&points, self.color(color[0]).opacity(part)),
            straight(&points, 0.8, self.color(color[1])),
        ]
    }

    /// Three thin lines as long as the room is heard.
    fn room(&self, b: Rect, y: f32) -> Vec<Shape> {
        let [loud, decay, gate] = self.room;
        let end = shapes::room_end(decay, gate).min(self.seen * 0.78);
        let level = loud.sqrt();
        let line = |n: f64| {
            let place = |i: usize| {
                let way = i as f64 / 55.;
                let at = way * end;
                let high = shapes::tail(at, decay, gate).powf(0.12) * (1. - way * way);
                let ripple = level * 6. * (at * 76. + n * 0.35).sin() * (at * 34.).sin();
                let y = y + (high * (6. * n + ripple)) as f32;
                b.origin + point(px(self.x(at)), px(y))
            };
            let light = (0.62 + 0.24 * level + 0.06 * n).clamp(0., 1.);
            let color = self.color(GREEN).opacity(light as f32);
            straight(&(0..56).map(place).collect::<Vec<_>>(), 1.1, color)
        };
        [-1., 0., 1.].into_iter().filter_map(line).collect()
    }

    fn front(&self, b: Rect) -> Vec<Shape> {
        let Some(layer) = self.strike.layers.first() else {
            return Vec::new();
        };
        let end = layer.end.min(self.seen);
        let wide = self.x(end) - LEFT;
        // A wave that is at least five points wide is seen as one.
        let is_line = layer
            .hertz
            .is_some_and(|it| it * self.seen * 5. <= WIDE.into());
        let count = match is_line {
            true => (wide * 1.8).ceil().clamp(32., 510.),
            false => wide.ceil().clamp(32., 330.),
        };
        let shape = layer.outline(end, count as usize, is_line);
        let mut heights = shape.heights().to_vec();
        if end == layer.end
            && let Some(last) = heights.last_mut()
        {
            *last = 0.;
        }
        let (middle, half) = self.plan.front;
        let half = half * self.height(layer.of);
        let at = Rect::new(
            b.origin + point(px(LEFT), px(middle - half)),
            size(px(wide), px(2. * half)),
        );
        let mut all = self.softer(&heights, at, is_line);
        let line = places(&heights, at, 1.);
        let ground = shaded(if self.on { FRONT } else { FRONT_OFF });
        let pale = self.color(PALE);
        match is_line {
            true => {
                all.extend(below(&line, at.center().y, ground));
                all.extend(straight(&line, 2.2, pale));
            }
            false => {
                all.extend(filled(&around(&heights, at), ground));
                all.extend(straight(&line, 1.6, pale));
                all.extend(straight(&places(&heights, at, -1.), 1.6, pale));
            }
        }
        all
    }

    /// The same hit struck softer and softer, the softest at the back.
    fn softer(&self, heights: &[f32], at: Rect, is_line: bool) -> Vec<Shape> {
        let hard = f64::from(USUAL_VELOCITY) / 127.;
        let [range, tone] = self.touch;
        let depth = self.plan.depth();
        let hit = |n: usize| {
            let way = n as f32 / SOFTER_HITS as f32;
            let velocity = hard * (1. - 0.7 * f64::from(way));
            let gain = velocity_gain(velocity, range) / velocity_gain(hard, range);
            let dark = velocity_tone(velocity, tone) - velocity_tone(hard, tone);
            // A strike and noise without their highest part are lower, too.
            let gain = if is_line { gain } else { gain * dark.exp2() };
            let mut at = at;
            at.origin.y -= px(depth * way);
            let line = places(heights, at, gain.sqrt() as f32);
            let color = crate::widgets::mix(self.color(SOFTER[0]), self.color(SOFTER[1]), way);
            let color = Hsla::from(color).opacity(0.84 - 0.28 * way);
            straight(&line, 1., color)
        };
        (1..=SOFTER_HITS).rev().filter_map(hit).collect()
    }

    fn axis(&self, b: Rect) -> Vec<Shape> {
        let y = self.plan.axis;
        let line = |from: f32, to: f32, width, color| {
            let ends = [from, to].map(|x| b.origin + point(px(x), px(y)));
            straight(&ends, width, self.color(color))
        };
        let end = self.x(self.strike.end().min(self.seen));
        let ticks = shapes::ticks(self.seen).into_iter().map(|at| {
            let top = b.origin + point(px(self.x(at)), px(y));
            straight(&[top, top + point(px(0.), px(4.))], 1., self.color(TICK))
        });
        let lines = [
            line(LEFT, LEFT + WIDE, 1., AXIS),
            line(LEFT, end, 1.6, GREEN),
        ];
        lines.into_iter().chain(ticks).flatten().collect()
    }
}
