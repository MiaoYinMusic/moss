//! The two LFOs and the envelope on the page Modulation.

use super::tiles::{Amp, mod_handles};
use super::*;
use drawing::{Shape, shaded, spot, straight};
use family::live::{News, Picture, bounds};
use gpui::{Hsla, canvas};
use moss_project_model::{TICKS_PER_QUARTER, Ticks};
use moss_project_session::sampler::{Swing, View, note_rate};
use moss_project_session::wave_synth::{Passing, Points, Stage, lfo_value};
use parts::look::{datum, ground, knob, open_card, signal, switch};
use parts::shapes::{self, RANDOM};
use std::cell::Cell;

pub(super) const ENV: [u16; 4] = [2055, 2056, 2057, 2058];

#[derive(Clone, Copy)]
pub(super) struct Lfo {
    base: u16,
    pub color: u32,
}

pub(super) const LFOS: [Lfo; 2] = [
    Lfo {
        base: 2060,
        color: 0x87b6eb,
    },
    Lfo {
        base: 2070,
        color: 0x81dbea,
    },
];
pub(super) const ENV_COLOR: u32 = 0xedbc83;

impl Lfo {
    fn ids(self) -> [u16; 6] {
        std::array::from_fn(|i| self.base + i as u16)
    }

    /// Start Offset hears only the first value of an LFO that starts with the note.
    pub(super) fn start_range(self, values: &BTreeMap<u16, f64>, full: [f64; 2]) -> [f64; 2] {
        let [shape, _, _, _, mode, fade] = self.ids();
        let shape = values[&shape] as usize;
        if values[&fade] > 0. {
            [0.; 2]
        } else if matches!(values[&mode], 1. | 2.) && shape != RANDOM {
            [0., 2. * lfo_value(shape, &Points::default(), 0., 0.) - 1.]
        } else {
            full
        }
    }

    pub(super) fn rate(self, params: &Parameters) -> u16 {
        let [_, rate, sync, note, ..] = self.ids();
        if params.value(sync) == 0. { rate } else { note }
    }

    pub(super) fn picture_numbers(self, values: &BTreeMap<u16, f64>) -> [f64; 2] {
        let wave = self.wave(values);
        [wave.shape as f64, wave.rounds.into()]
    }

    pub(super) fn cycles(self, values: &BTreeMap<u16, f64>, bpm: f64, bar: f64) -> f64 {
        let [_, rate, sync, note, _, fade] = self.ids();
        let get = |id| values.get(&id).copied().unwrap_or(parameter(id).default);
        let rate = if get(sync) == 0. {
            get(rate)
        } else {
            let bpm = if bpm > 0. { bpm } else { 120. };
            note_rate(parameter(note).item(get(note)) as u32, bpm, bar)
        };
        0.001 * get(fade) * rate
    }

    pub(super) fn wave(self, values: &BTreeMap<u16, f64>) -> Wave {
        let [shape, _, _, _, mode, _] = self.ids();
        Wave {
            shape: parameter(shape).item(values[&shape]),
            rounds: if parameter(mode).item(values[&mode]) == 2 {
                1
            } else {
                2
            },
        }
    }
}

/// LFO 1, LFO 2 and Mod Env.
pub(super) fn frames(layout: Layout) -> [Frame; 3] {
    Layout::split(layout.knobs(), None)
}

pub(super) fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    matrix::controls(panel, layout, cx)
}

fn plot(frame: Frame) -> Frame {
    let (x, y, w, h) = frame;
    let (side, top, high) = if h < 200. {
        (9., 33., 48.)
    } else {
        (11., 39., 80.)
    };
    (x + side, y + top, w - 2. * side, high)
}

pub(super) fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let [first, second, env] = frames(layout);
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let low = is_low(layout);
    let rows = div().children(LFOS.into_iter().zip([first, second]).map(|(lfo, at)| {
        let (_, _, w, h) = at;
        let side = if low { 9. } else { 11. };
        let label = if low { 6. } else { 9. };
        let top = if low { 83. } else { 125. };
        let [_, _, sync, _, mode, fade] = lfo.ids();
        let (name, card) = if lfo.base == LFOS[0].base {
            (t!("LFO 1"), n!("LFO 1"))
        } else {
            (t!("LFO 2"), n!("LFO 2"))
        };
        let color = signal(on, lfo.color);
        let sign = parts::placed((w - side - 195., label, 195., 24.));
        let ring = |id, x: f32, ring| {
            parts::placed((x - 35., top, 70., h - top - 9.)).child(knob(
                params,
                &Slot::new(id, ring),
                on,
            ))
        };
        let button_top = if low { 97. } else { 142. };
        let left = w - side - 116.;
        open_card(at, card)
            .child(heading((side, label, 71., 24.), name, color))
            .child(lfo.signs(params, sign, color))
            .child(ring(lfo.rate(params), if low { 47. } else { 48. }, Middle))
            .child(ring(fade, if low { 123. } else { 122. }, Small))
            .child(
                parts::placed((left, button_top, 116., 24.)).child(
                    switch(params, sync, n!("Sync"))
                        .w_full()
                        .when(!on && params.value(sync) != 0., |face| {
                            face.bg(rgb(0x393d3e)).text_color(signal(on, look::GREEN))
                        }),
                ),
            )
            .child(parts::placed((left, button_top + 28., 116., 24.)).child(datum(params, mode)))
    }));
    let (_, _, w, h) = env;
    let at = plot((0., 0., w, h));
    let shape = Amp::modulation(params.values(), (at.2, at.3));
    let top = if low { 83. } else { 125. };
    let row = (at.0, top, at.2, h - top - 9.);
    let env = open_card(env, n!("Mod Env"))
        .child(heading(
            (at.0, if low { 6. } else { 9. }, at.2, 24.),
            t!("Mod Env"),
            signal(on, ENV_COLOR),
        ))
        .child(parts::placed(at).children(mod_handles(params, shape)))
        .children(ENV.into_iter().enumerate().map(|(i, id)| {
            let width = row.2 / 4.;
            let frame = (row.0 + i as f32 * width, row.1, width, row.3);
            parts::placed(frame).child(knob(params, &Slot::new(id, Small), on))
        }));
    rows.child(env)
}

fn heading(at: Frame, name: &'static str, color: Hsla) -> Div {
    parts::placed(at)
        .flex()
        .items_center()
        .text_color(color)
        .child(parts::heading(name))
}

impl Lfo {
    fn signs(self, params: &Parameters, frame: Div, color: Hsla) -> Div {
        let i = Cell::new(0);
        let frame = frame.flex().gap(px(3.));
        params
            .each_item(frame, self.base, |label, chosen| {
                let shape = i.replace(i.get() + 1);
                let ink = if chosen { color } else { rgb(look::DIM).into() };
                let draw = move |b: Rect, (), w: &mut Window, _cx: &mut App| {
                    drawing::made_for(w.scale_factor(), || {
                        let field = inside(b, 5., 6.);
                        let line = match shape {
                            RANDOM => steps_sign(field),
                            _ => Wave { shape, rounds: 1 }.line(field, [0.; 2], 0., 0.),
                        };
                        if let Some((line, ink)) = straight(&line, 1.5, ink) {
                            w.paint_path(line, ink);
                        }
                    });
                };
                div()
                    .w(px(30.))
                    .h(px(24.))
                    .flex_none()
                    .relative()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(rgb(if chosen { 0x111314 } else { 0x393d3e }))
                    .when(chosen, |face| face.border_1().border_color(color))
                    .hover(|face| face.bg(rgb(0x414548)))
                    .child(canvas(|_, _, _| (), draw).absolute().inset_0())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .id((label, usize::from(self.base)))
                            .tooltip(widgets::tip(label)),
                    )
            })
            .children(params.hand_over_corner(self.base, 8.))
    }
}

pub(super) fn steps_sign(field: Rect) -> Vec<Pos> {
    let steps = [50., 86., 15., 65., 0., 36., 78.];
    let step = 100. / steps.len() as f64;
    steps
        .into_iter()
        .enumerate()
        .flat_map(|(i, level)| [i, i + 1].map(|end| shapes::place(field, step * end as f64, level)))
        .collect()
}

pub(super) fn inside(b: Rect, x: f32, y: f32) -> Rect {
    let pad = point(px(x), px(y));
    Rect::from_corners(b.origin + pad, b.bottom_right() - pad)
}

#[derive(Clone, Copy)]
pub(super) struct Wave {
    shape: usize,
    rounds: u8,
}

impl Wave {
    pub(super) fn line(self, b: Rect, random: [f32; 2], offset: f64, fade_cycles: f64) -> Vec<Pos> {
        let rounds = f64::from(self.rounds);
        let jumps = (1..2 * self.rounds).map(|i| f64::from(i) / (2. * rounds));
        let points = Points::default();
        shapes::line(b, jumps, |time| {
            let time = time * rounds;
            let cycle = time.floor();
            let random = (f64::from(random[cycle as usize]) + 1.) * 0.5;
            let level = lfo_value(self.shape, &points, time - cycle, random);
            let fade = if fade_cycles > 0. {
                ((offset + time) / fade_cycles).clamp(0., 1.)
            } else {
                1.
            };
            50. + (level - 0.5) * 100. * fade
        })
    }

    pub(super) fn dot(self, b: Rect, swing: Swing) -> Pos {
        let time = f64::from(swing.way) / f64::from(self.rounds);
        shapes::place(b, 100. * time, 50. + 50. * f64::from(swing.level))
    }

    pub(super) fn is_random(self) -> bool {
        self.shape == RANDOM
    }

    pub(super) fn one(self) -> Self {
        Self { rounds: 1, ..self }
    }

    pub(super) fn phase(self, swing: Swing) -> Swing {
        let way = if self.rounds == 1 {
            swing.way
        } else {
            swing.way.fract()
        };
        Swing { way, ..swing }
    }

    fn curve(self, b: Rect, color: Hsla, random: [f32; 2], offset: f64, fade: f64) -> Vec<Shape> {
        let line = self.line(b, random, offset, fade);
        let y = b.center().y;
        let ends = [point(b.left(), y), point(b.right(), y)];
        let mid = straight(&ends, 1., color.opacity(0.13));
        let above = line.iter().map(|p| point(p.x, p.y.min(y)));
        let above: Vec<_> = [ends[0]]
            .into_iter()
            .chain(above)
            .chain([ends[1]])
            .collect();
        let light = [0.28, 0.].map(|part| color.opacity(part));
        let shade = shaded(&above, Rect::from_corners(b.origin, ends[1]), light);
        [mid, shade, straight(&line, 1.8, color)]
            .into_iter()
            .flatten()
            .collect()
    }
}

pub(super) const RANDOM_AT_REST: [f32; 2] = [0.62, -0.38];

/// The beginning of the visible pair of cycles stays put while the dot travels.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Trace {
    pub swing: Option<Swing>,
    pub random: [f32; 2],
    offset: f64,
    fade: f64,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            swing: None,
            random: RANDOM_AT_REST,
            offset: 0.,
            fade: 0.,
        }
    }
}

pub(super) struct Motion {
    pub lfos: [Trace; 2],
    pub bar: f64,
}

impl Default for Motion {
    fn default() -> Self {
        // Before the first news there is no time signature to look at.
        Self {
            lfos: [Trace::default(); 2],
            bar: 4.,
        }
    }
}

impl Motion {
    pub(super) fn hear(&mut self, news: &News, old: &View, now: &View) -> bool {
        let tick = (news.song.beat * TICKS_PER_QUARTER as f64) as Ticks;
        let bar = news.ask.bars().at(tick).signature.bar_length();
        self.bar = bar as f64 / TICKS_PER_QUARTER as f64;
        let note = |view: &View| view.voices[0].map(|voice| (voice.zone, voice.key));
        let mark = |passing: Passing| match passing.stage {
            Stage::Over => None,
            Stage::Sustain | Stage::Hold => Some((passing.stage, 0., passing.level)),
            _ => Some((passing.stage, passing.way, passing.level)),
        };
        let mut changed = mark(old.envelopes[2]) != mark(now.envelopes[2]);
        for (i, lfo) in LFOS.into_iter().enumerate() {
            let trace = &mut self.lfos[i];
            let before = *trace;
            let fade = lfo.cycles(news.heard, news.song.bpm, self.bar);
            let swing = now.lfos[i];
            let active = note(now).is_some() && matrix::used(news.heard, i);
            if active {
                let new_note = note(old) != note(now) || before.swing.is_none();
                if new_note {
                    trace.random = RANDOM_AT_REST;
                }
                let once = matches_once(lfo, news.heard);
                let cycle = usize::from(swing.way >= 1. && !once);
                trace.random[cycle] = swing.random;
                let start = f64::from(swing.fade) * fade - f64::from(swing.way);
                if once && swing.way == 1. && fade > 1. {
                    // The phase is parked at the end, but the note's Fade In is still running.
                    trace.offset = start;
                } else if new_note || before.fade != fade {
                    trace.offset = if swing.fade >= 1. { fade } else { start };
                } else if swing.fade < 1. && !once {
                    // Round relative to the phase of the first pair, also when we miss its wrap.
                    trace.offset += 2. * ((start - trace.offset) * 0.5).round();
                } else if before.swing.is_some_and(|old| old.way > swing.way) {
                    trace.offset = fade;
                }
                trace.swing = Some(swing);
            } else {
                *trace = Trace::default();
            }
            trace.fade = fade;
            changed |= before != *trace;
        }
        changed
    }
}

impl Trace {
    /// The cycle in the small picture is the one that contains the dot.
    pub(super) fn cycle(self, wave: Wave) -> (f32, f64) {
        let cycle = self
            .swing
            .map_or(0, |swing| usize::from(wave.rounds == 2 && swing.way >= 1.));
        (self.random[cycle], self.offset + cycle as f64)
    }
}

fn matches_once(lfo: Lfo, values: &BTreeMap<u16, f64>) -> bool {
    let mode = lfo.base + 4;
    values
        .get(&mode)
        .is_some_and(|&value| parameter(mode).item(value) == 2)
}

pub(super) fn env_dot(b: Rect, amp: Amp, passing: &Passing) -> Option<Pos> {
    let (x, y) = amp.passing(passing)?;
    Some(b.origin + point(px(x), px(y)))
}

pub(super) fn pictures(shown: &Shown, now: &View, motion: &Motion, layout: Layout) -> Vec<Picture> {
    let on = shown.is_on;
    let [a, b, env] = frames(layout).map(plot);
    let mut pictures = Vec::new();
    for (i, (lfo, at)) in LFOS.into_iter().zip([a, b]).enumerate() {
        let wave = lfo.wave(shown.heard);
        let active = on && matrix::used(shown.heard, i);
        let trace = motion.lfos[i];
        let (random, offset) = if active {
            (trace.random, trace.offset)
        } else {
            (RANDOM_AT_REST, 0.)
        };
        let random = if wave.shape == RANDOM {
            random
        } else {
            [0.; 2]
        };
        let fade = lfo.cycles(shown.heard, shown.song.bpm, motion.bar);
        let color = signal(on, lfo.color);
        pictures.push(Picture {
            at,
            of: vec![
                on as u8 as f64,
                wave.shape as f64,
                wave.rounds.into(),
                offset,
                fade,
                random[0].into(),
                random[1].into(),
            ],
            draw: Box::new(move |b| {
                ground(b)
                    .into_iter()
                    .chain(wave.curve(inside(b, 4., 4.), color, random, offset, fade))
                    .collect()
            }),
        });
        let dot = trace
            .swing
            .filter(|_| active)
            .map(|swing| wave.dot(inside(bounds((0., 0., at.2, at.3)), 4., 4.), swing));
        pictures.push(dots(at, dot.map(|at| (at, color)).into_iter().collect()));
    }
    let amp = Amp::modulation(shown.heard, (env.2, env.3));
    let color = signal(on, ENV_COLOR);
    pictures.push(Picture {
        at: env,
        of: ENV
            .map(|id| shown.heard[&id])
            .into_iter()
            .chain([on as u8 as f64])
            .collect(),
        draw: Box::new(move |b| {
            ground(b)
                .into_iter()
                .chain(amp.shapes(b, color.opacity(0.8), color))
                .collect()
        }),
    });
    let dot = on
        .then(|| env_dot(bounds((0., 0., env.2, env.3)), amp, &now.envelopes[2]))
        .flatten();
    pictures.push(dots(env, dot.map(|at| (at, color)).into_iter().collect()));
    pictures.extend(matrix::pictures(shown, now, motion, layout));
    pictures
}

pub(super) fn dots(at: Frame, dots: Vec<(Pos, Hsla)>) -> Picture {
    let of = dots
        .iter()
        .flat_map(|(at, color)| {
            [
                f32::from(at.x),
                f32::from(at.y),
                color.h,
                color.s,
                color.l,
                color.a,
            ]
            .map(f64::from)
        })
        .collect();
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            dots.iter()
                .filter_map(|(at, color)| spot(b.origin + *at, 2.5, *color))
                .collect()
        }),
    }
}

pub(super) fn notes(shown: &Shown, notes: &mut BTreeMap<u16, Note>) {
    for (id, name) in ENV
        .into_iter()
        .zip([t!("Attack"), t!("Decay"), t!("Sustain"), t!("Release")])
    {
        notes.entry(id).or_default().name = Some(name);
    }
    let names = [
        [
            t!("LFO 1 Shape"),
            t!("LFO 1 Rate"),
            t!("LFO 1 Sync"),
            t!("LFO 1 Note"),
            t!("LFO 1 Mode"),
            t!("LFO 1 Fade In"),
        ],
        [
            t!("LFO 2 Shape"),
            t!("LFO 2 Rate"),
            t!("LFO 2 Sync"),
            t!("LFO 2 Note"),
            t!("LFO 2 Mode"),
            t!("LFO 2 Fade In"),
        ],
    ];
    for (lfo, whole) in LFOS.into_iter().zip(names) {
        for (id, name) in lfo.ids().into_iter().zip(whole) {
            notes.entry(id).or_default().whole_name = Some(name);
        }
        let [_, rate, _, note, mode, fade] = lfo.ids();
        for (id, name) in [
            (rate, t!("Rate")),
            (note, t!("Note")),
            (mode, t!("Mode")),
            (fade, t!("Fade In")),
        ] {
            notes.entry(id).or_default().name = Some(name);
        }
    }
    matrix::notes(shown, notes);
}
