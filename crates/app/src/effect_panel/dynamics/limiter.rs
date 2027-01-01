//! The Limiter window shows the tips it cuts off and the loudness of the song.

use super::*;
use family::Open;
use family::live::Wants;
use moss_effects::answer;
use parts::look::{Ring, Slot, Way};
use parts::tags::{Side, names};
use pull::Pull;
use sketch::{Ink, Sketch};

const INPUT_GAIN: u16 = 0;
const CEILING: u16 = 1;
const RELEASE: u16 = 2;
const AUTO_RELEASE: u16 = 3;
const LOOKAHEAD: u16 = 26;

const LAYOUT: Layout = Layout::PLAIN;
const HISTORY: Frame = (60., 92., 728., 216.);
/// How many dB one sees, wherever the top is.
const SEEN: f32 = 27.;
const TOP: &str = "limiter-top";
/// A scale is never 0, and the top can be.
const OFFSET: f32 = 100.;
const CARDS: [f32; 2] = [478., 310.];
const TICKS: [f32; 3] = [-24., -14., -6.];

pub(in crate::effect_panel) const LIMITER: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes: |_| BTreeMap::new(),
    live: || Box::new(Limiter::default()),
    sketch,
    own: None,
};

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let top = panel.scale(TOP, cx) - OFFSET;
    let clear = |panel: &mut Panel, cx: &mut Context<Panel>| {
        panel.tell(cx, |own: &mut Limiter| own.pass.clear_max());
    };
    div()
        .children(level_words(HISTORY, (top, SEEN), 6.))
        .child(grips(params, layout, top))
        .child(status(panel, layout, clear, cx))
}

fn grips(params: &Parameters, layout: Layout, top: f32) -> Div {
    let (x, y, w, h) = HISTORY;
    let (left, upper, ..) = layout.stage();
    let (x, y) = (x - left, y - upper);
    let at = |x, y| point(px(x), px(y));
    let inside = Rect::new(at(x, y), size(px(w), px(h)));
    let turn = |id, x| {
        let value = params.value(id);
        let from = at(x, y + h * down(value as f32 - top, SEEN));
        let pull = Pull::to(format!("limiter-{id}"), vec![id], from, move |to| {
            // A grip pinned to an edge still turns from its true value.
            let by = (to.y - from.y) / px(h);
            vec![(id, value - f64::from(by * SEEN))]
        });
        (from, pull)
    };
    let (gain, gain_pull) = turn(INPUT_GAIN, x + 5.);
    let (ceiling, ceiling_pull) = turn(CEILING, x + w - 5.);
    let (i, c) = (f32::from(gain.y), f32::from(ceiling.y));
    let gain_y = if c < i && i < y + h - 23. {
        i + 15.
    } else {
        (i - 15.).min(c - 13.)
    };
    let names = names(
        vec![
            look::name(params, gain, &[INPUT_GAIN])
                .side(Side::At(at(x + 16., gain_y.max(y + 9.))))
                .within(inside),
            look::name(params, ceiling, &[CEILING])
                .side(Side::EndsAt(at(x + w - 16., (c - 26.).max(y + 9.))))
                .within(inside),
        ],
        Vec::new(),
    );
    placed(layout.stage())
        .child(names.size_full())
        .child(look::line_grip(
            params,
            point(px(x), ceiling.y),
            w,
            ceiling,
            Way::Up,
            ceiling_pull,
        ))
        .child(look::grip_at(params, gain, Way::Up, gain_pull))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let [bank, loudness] = Layout::split(layout.knobs(), Some(CARDS));
    let auto = look::switch(params, AUTO_RELEASE, n!("Auto Release"))
        .w_full()
        .px_0();
    let dials = [
        Slot::new(INPUT_GAIN, Ring::Large).wide(100.),
        Slot::new(CEILING, Ring::Large).wide(100.),
        Slot::new(RELEASE, Ring::Middle)
            .wide(169.)
            .beside(div().w(px(86.)).child(auto)),
    ];
    let delta = look::monitor(params, DELTA, None, n!("Delta")).w_full();
    let end = placed((369., 0., 109., bank.3))
        .child(placed((0., 27., 1., 70.)).child(look::divider()))
        .child(placed((9., 20., 91., 16.)).child(label(t!("Lookahead")).text_center()))
        .child(placed((9., 46., 91., 24.)).child(look::compact_tabs(params, LOOKAHEAD)))
        .child(placed((9., 80., 91., 24.)).child(delta));
    let bank = look::knob_row(bank, n!("Limiter"), params, !panel.data.bypassed, dials).child(end);

    let slot = panel.data.slot;
    let restart = move |panel: &mut Panel, cx: &mut Context<Panel>| {
        panel.tell(cx, |own: &mut Limiter| own.readings = Readings::default());
        cx.emit(PanelEvent::RestartLoudness { slot });
    };
    let reset = look::action(panel, "reset-loudness", n!("Reset"), false, restart, cx)
        .w_full()
        .tooltip(widgets::tip(t!("Measures from here")));
    let loudness = look::open_card(loudness, n!("Loudness"))
        .child(placed((12., 12., 185., 16.)).child(parts::heading(t!("Loudness"))))
        .child(placed((242., 8., 56., 24.)).child(reset))
        .child(placed((12., 36., 122., 18.)).child(label(t!("Integrated"))))
        .child(placed((142., 36., 1., 54.)).child(look::divider()))
        .children(
            stats()
                .into_iter()
                .enumerate()
                .map(|(n, name)| placed((155., 36. + 18. * n as f32, 81., 18.)).child(label(name))),
        )
        .children(TICKS.map(|db| {
            let x = 12. + 286. * meter_way(f64::from(db));
            let tick = label(level_word(db)).line_height(px(13.)).text_center();
            placed((x - 18., 104., 36., 13.)).child(tick)
        }));
    div().child(bank).child(loudness)
}

fn stats() -> [&'static str; 3] {
    [t!("Short-Term"), t!("Momentary"), t!("True Peak")]
}

fn label(says: impl Into<SharedString>) -> Div {
    axis_word(says)
        .line_height(px(18.))
        .text_color(rgb(look::DIM))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Readings {
    integrated: Option<f64>,
    short_term: Option<f64>,
    momentary: Option<f64>,
    peak: Option<f64>,
}

impl Readings {
    /// The device counts only the song, so what it says of all of it stays after a stop. The last
    /// seconds fall silent then, so those of the song are kept.
    fn hear(&mut self, news: &News, is_song: bool) -> bool {
        let mut next = *self;
        let read = news.ask.loudness();
        next.integrated = read.map(|read| read.integrated).filter(|db| db.is_finite());
        next.peak = read
            .filter(|read| read.true_peak > 0.)
            .map(|read| 20. * f64::from(read.true_peak).log10());
        // A restart can be waiting on the audio thread while the old short readings are there.
        if is_song && next.peak.is_some() {
            next.short_term = read.map(|read| read.short_term).filter(|db| db.is_finite());
            next.momentary = read.map(|read| read.momentary).filter(|db| db.is_finite());
        }
        std::mem::replace(self, next) != next
    }

    fn peak(self) -> String {
        self.peak
            .map_or_else(|| number(None), |db| t!("{db} dB", db = number(Some(db))))
    }

    fn words(self, (x, y, ..): Frame, on: bool) -> Vec<(Frame, Div)> {
        let value = |size, color, says: String| {
            div()
                .whitespace_nowrap()
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(widgets::even_digits())
                .text_size(px(size))
                .text_color(color)
                .child(says)
        };
        let integrated = div()
            .flex()
            .items_baseline()
            .gap(px(4.))
            .line_height(px(30.))
            .child(value(
                26.,
                look::signal(on, look::HELD_TEXT),
                number(self.integrated),
            ))
            .child(label(t!("LUFS")));
        let mut words = vec![((x + 12., y + 54., 122., 32.), integrated)];
        let ink = look::signal(on, look::INK);
        let values = [number(self.short_term), number(self.momentary), self.peak()];
        for (n, says) in values.into_iter().enumerate() {
            let at = (x + 226., y + 36. + 18. * n as f32, 72., 18.);
            words.push((at, value(12., ink, says).line_height(px(18.)).text_right()));
        }
        words
    }
}

fn number(db: Option<f64>) -> String {
    db.map_or_else(|| "—".into(), |db| format!("{db:.1}").replace('-', "−"))
}

#[derive(Default)]
struct Limiter {
    pass: Pass,
    readings: Readings,
    /// A curve can turn it on, and then the notice comes.
    delta: bool,
}

impl Alive for Limiter {
    fn forget(&mut self) {
        self.pass = Pass::default();
        self.readings = Readings::default();
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let output = |reading: &Reading| reading.level - reading.reduction;
        // This window has no dot.
        let history = self.pass.hear(news, |_| [0.; 2], output);
        let delta = news.heard.get(&DELTA).is_some_and(|value| *value != 0.);
        Wants {
            pictures: self.readings.hear(news, self.pass.is_song()) || history,
            controls: std::mem::replace(&mut self.delta, delta) != delta,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let gain = shown.values[&INPUT_GAIN] as f32;
        let peak = self.pass.highest_level().unwrap_or(f32::NEG_INFINITY);
        let top = 3. * ((gain + 5.).max(peak + 3.) / 3.).ceil();
        vec![(TOP, OFFSET + top)]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let top = shown.scale(TOP) - OFFSET;
        let on = shown.is_on;
        let levels = steps(top, SEEN, 3.)
            .map(|(db, way)| {
                let ink = if db == 0. {
                    0xffffff47
                } else if db % 6. == 0. {
                    LINE
                } else {
                    0xffffff08
                };
                (way, ink)
            })
            .collect();
        let of = [f64::from(top)];
        let draw = move |piece: &Piece<4>, b| trace(piece, b, top, on);
        let mut pictures = self.pass.drawn(HISTORY, levels, &of, draw, on);
        pictures.push(ceiling(top, shown));
        let [_, loudness] = Layout::split(layout.knobs(), Some(CARDS));
        let is_song = self.pass.is_song() && on;
        pictures.push(meter(loudness, self.readings, is_song));
        pictures
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        let [_, loudness] = Layout::split(layout.knobs(), Some(CARDS));
        vec![loudness]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let mut words = Vec::from(self.pass.status_words(layout, shown.is_on));
        words.extend(self.pass.beat_words(HISTORY));
        let (x, y, w, h) = HISTORY;
        // Ceiling has its line in the upper half, unless Input Gain is high or Ceiling is low.
        let line = h * down(
            shown.heard[&CEILING] as f32 + OFFSET - shown.scale(TOP),
            SEEN,
        );
        let middle = if line < h * 0.42 { 0.62 } else { 0.28 };
        words.extend(self.pass.nothing_yet((x + w * 0.5, y + h * middle)));
        let [_, loudness] = Layout::split(layout.knobs(), Some(CARDS));
        words.extend(self.readings.words(loudness, shown.is_on));
        words
    }
}

/// One beat of the history: what the Limiter takes away stands between what comes in and what
/// goes out.
fn trace(piece: &Piece<4>, b: Rect, top: f32, on: bool) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for run in piece.runs() {
        let strength = if run.is_now && !piece.resting && on {
            1.
        } else {
            PAST_STRENGTH
        };
        let tint = |ink, alpha: f32| look::signal(on, ink).opacity(alpha * strength);
        let line = |channel| run.line(channel, b, |db| down(db - top, SEEN));
        let (input, output) = (line(KEY), line(OUTPUT));
        let ground = [tint(GROUND[0], 0.44), tint(GROUND[1], 0.035)];
        shapes.extend(shaded_below(&output, b, ground));
        if input != output {
            let around: Vec<_> = input.iter().chain(output.iter().rev()).copied().collect();
            shapes.extend(drawing::filled(&around, tint(look::GOLD, 0.82)));
        }
        shapes.extend(straight(&input, 1.45, tint(0xd4dbdc, 1.)));
        shapes.extend(straight(&output, 1.8, tint(look::GREEN, 1.)));
    }
    shapes
}

fn ceiling(top: f32, shown: &Shown) -> Picture {
    let [set, heard] = [shown.values, shown.heard].map(|values| values[&CEILING]);
    let ink = look::signal(shown.is_on, 0xf5f8f5);
    Picture {
        at: HISTORY,
        of: vec![set, heard, f64::from(top)],
        draw: Box::new(move |b| {
            let line = |db: f64, width, ink: Hsla| {
                let y = b.top() + b.size.height * down(db as f32 - top, SEEN);
                level(b, y, width, ink)
            };
            let behind = (set != heard)
                .then(|| line(set, 1.4, ink.opacity(0.55)))
                .flatten();
            behind.into_iter().chain(line(heard, 1.6, ink)).collect()
        }),
    }
}

fn meter_way(db: f64) -> f32 {
    (1. + db / 36.).clamp(0., 1.) as f32
}

fn meter((x, y, ..): Frame, readings: Readings, is_song: bool) -> Picture {
    let fill = readings.momentary.filter(|_| is_song).map_or(0., meter_way);
    let mark = readings.short_term.filter(|_| is_song).map(meter_way);
    Picture {
        at: (x + 12., y + 96., 286., 6.),
        of: vec![f64::from(fill), f64::from(mark.unwrap_or(-1.))],
        draw: Box::new(move |b| {
            let x = |way| b.left() + b.size.width * way;
            let mut shapes = Vec::from_iter(drawing::rounded(b, px(2.), rgb(0x141716)));
            let width = drawing::on_edge(x(fill)) - drawing::on_edge(b.left());
            if width > px(0.) {
                let filled = Rect::new(b.origin, size(width, b.size.height));
                shapes.extend(drawing::rounded(filled, px(2.), rgb(look::GREEN)));
            }
            for db in TICKS {
                let x = x(meter_way(f64::from(db)));
                let tick = Rect::new(point(x, b.bottom() - px(3.)), size(px(1.), px(5.)));
                shapes.extend(upright(tick, x, 1., rgb(look::DIM)));
            }
            if let Some(mark) = mark {
                let ends = [-6., 6.].map(|by| point(x(mark), b.center().y + px(by)));
                shapes.extend(straight(&ends, 5., rgb(0x111111)));
                shapes.extend(straight(&ends, 3., rgb(look::INK)));
            }
            shapes
        }),
    }
}

fn sketch(values: &Values, (w, h): (f32, f32)) -> Sketch {
    let ways: Vec<_> = (0..=40).map(|n| n as f64 / 40.).collect();
    let times: Vec<_> = ways.iter().map(|way| way * 0.65).collect();
    let hits = |t: f64| {
        let first = 2. - 100. * (t - 0.055).abs();
        let next = 1. - 150. * (t - 0.38).abs();
        first.max(next).max(-10.)
    };
    let value = |id| values[&id];
    let slices = answer(Effect::Limiter, &value, 12_000., &times, &hits, None);
    let y = |db: f32| (6. - db).clamp(1., h - 1.);
    let places = ways.iter().zip(times.iter().zip(slices));
    let (input, output): (Vec<_>, Vec<_>) = places
        .map(|(&way, (&time, slice))| {
            let x = 1. + (w - 2.) * way as f32;
            let input = hits(time) + value(INPUT_GAIN);
            ((x, y(input as f32)), (x, y(decibels(slice.output))))
        })
        .unzip();
    let limit = y(value(CEILING) as f32);
    let gold = input.into_iter().chain(output.iter().rev().copied());
    Sketch::default()
        .line(vec![(1., limit), (w - 1., limit)], 1., Ink::Behind)
        .surface(gold.collect(), Ink::Own(0xe6b8408c))
        .line(output, 1.4, Ink::Front)
}

/// Hidden pictures of the window. A real Limiter plays the mix.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::FamilyCapture;
    use bench::{Bench, guitars, mix, preset};

    const PLAIN: FamilyCapture = FamilyCapture::new(Face::Fx(Effect::Limiter), LAYOUT, &LIMITER);
    const PLAYING: FamilyCapture = FamilyCapture {
        prepare: Some(|panels, data, cx| play(panels, data, &[], cx)),
        ..PLAIN
    };

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        ("effect-limiter", PLAYING),
        (
            "effect-limiter-pulled",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(CEILING, -6.)], cx)),
                input: Some(hold_ceiling),
                ..PLAYING
            },
        ),
        (
            "effect-limiter-presets",
            FamilyCapture {
                browse: true,
                ..PLAYING
            },
        ),
        (
            "effect-limiter-rest",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let (slot, mut bench) = prepare(panels, data, &[], &[], cx);
                    bench.show(7.98, (&mix, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-limiter-live",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let (slot, mut bench) = prepare(panels, data, &[(CEILING, -8.)], &[], cx);
                    bench.show(7.98, (&mix, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                    bench.stand(4_800, &guitars);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-limiter-fresh",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let defaults = [(INPUT_GAIN, 0.), (LOOKAHEAD, 0.)];
                    let (slot, bench) = prepare(panels, data, &defaults, &[], cx);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-limiter-delta",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(DELTA, 1.)], cx)),
                ..PLAYING
            },
        ),
        (
            "effect-limiter-curve",
            FamilyCapture {
                prepare: Some(|panels, mut data, cx| {
                    data.automated.insert(CEILING);
                    let (slot, bench) = prepare(panels, data, &[], &[(CEILING, -6.)], cx);
                    passes(panels, slot, bench, cx);
                }),
                ..PLAYING
            },
        ),
        (
            "effect-limiter-hands",
            FamilyCapture {
                family: &OTHERS,
                ..PLAYING
            },
        ),
        (
            "effect-limiter-scale",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(INPUT_GAIN, 24.)], cx)),
                ..PLAYING
            },
        ),
    ];

    const OTHERS: Family = Family {
        notes: |_| {
            let hand = || Note {
                hand: Some("Anna".into()),
                ..Note::default()
            };
            let knobs = Effect::Limiter.parameters().iter();
            knobs.map(|knob| (knob.id, hand())).collect()
        },
        ..LIMITER
    };

    fn prepare(
        panels: &mut Panels,
        data: PanelData,
        changes: &[(u16, f64)],
        heard: &[(u16, f64)],
        cx: &mut Context<Panels>,
    ) -> (u128, Bench) {
        let changes = [&[(INPUT_GAIN, 4.)], changes].concat();
        let data = preset(data, ("Streaming", t!("Stereo Out")), &changes);
        let slot = data.slot;
        let playing = with(&data.values, heard);
        panels.set_data(vec![data], cx);
        (slot, Bench::new(Effect::Limiter, &playing))
    }

    fn passes(panels: &mut Panels, slot: u128, mut bench: Bench, cx: &mut Context<Panels>) {
        bench.show(8., (&mix, None), slot, panels, cx);
        bench.at = 0;
        bench.show(7.06, (&mix, None), slot, panels, cx);
    }

    fn play(
        panels: &mut Panels,
        data: PanelData,
        changes: &[(u16, f64)],
        cx: &mut Context<Panels>,
    ) {
        let (slot, bench) = prepare(panels, data, changes, &[], cx);
        passes(panels, slot, bench, cx);
    }

    fn hold_ceiling(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let at = |panel: &Panel, _: &Window, cx: &App| {
            let db = panel.parameters.read(cx).value(CEILING) as f32;
            let top = panel.scale(TOP, cx) - OFFSET;
            let (x, y, w, h) = HISTORY;
            point(px(x + w - 5.), px(y + h * down(db - top, SEEN)))
        };
        bench::press(panels, at, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::bench::Bench;
    use super::test_parts::{
        self, paint, parameters, peak, room, silence, tone, tone_at, values, width,
    };
    use super::*;
    use crate::effect_panel::family::homes::{self, Look};
    use crate::effect_panel::tests::{center, click};
    use crate::ui_tests::automation::in_each_language;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::time::Duration;

    const DEVICE: Face = Face::Fx(Effect::Limiter);
    const HEAD: usize = 9;
    const CEILING_LINE: usize = 10;
    const BAR: usize = 11;
    const ALL: usize = 12;

    fn open<'a>(
        cx: &'a mut TestAppContext,
        changes: &[(u16, f64)],
    ) -> (Entity<Panels>, &'a mut VisualTestContext) {
        test_parts::open(cx, DEVICE, &LIMITER, changes)
    }

    fn tell(panels: &Entity<Panels>, bench: &Bench, cx: &mut VisualTestContext) {
        panels.update(cx, |p, cx| bench.tell(|news| p.hear(7, news, cx)));
    }

    fn state<R>(
        panels: &Entity<Panels>,
        cx: &mut VisualTestContext,
        read: impl FnOnce(&Panel, &Limiter, &App) -> R,
    ) -> R {
        cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            read(panel, panel.own(cx), cx)
        })
    }

    fn scale(panels: &Entity<Panels>, cx: &mut VisualTestContext) -> f32 {
        state(panels, cx, |panel, _, cx| panel.scale(TOP, cx) - OFFSET)
    }

    fn shown_loudness(
        panels: &Entity<Panels>,
        cx: &mut VisualTestContext,
    ) -> (Readings, Option<f32>) {
        state(panels, cx, |_, own, _| (own.readings, own.pass.max))
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..60 {
            cx.executor().advance_clock(Duration::from_millis(16));
            let asked = cx.update(|w, cx| w.simulate_next_frame(cx));
            paint(cx);
            if asked == 0 {
                return;
            }
        }
        panic!("the scale is still moving");
    }

    fn grip(id: u16) -> &'static str {
        match id {
            INPUT_GAIN => "limiter-0",
            CEILING => "limiter-1",
            _ => unreachable!("only Input Gain and Ceiling have grips"),
        }
    }

    #[test]
    fn another_song_has_no_readings_from_the_same_limiter() {
        let mut own = Limiter::default();
        let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &[(CEILING, -14.)]));
        bench.tell(|news| own.hear(news, Open::default()));
        bench.play(48_000, &tone(-3.), None);
        bench.tell(|news| own.hear(news, Open::default()));
        assert!(own.readings.integrated.is_some() && own.readings.peak.is_some());
        assert!(own.readings.momentary.is_some() && own.readings.short_term.is_some());
        assert!(own.pass.max.is_some());

        bench.stand(4096, &silence);
        own.forget();
        bench.controls.begin_history();
        bench.controls.restart_loudness();
        bench.tell(|news| own.hear(news, Open::default()));
        assert_eq!(own.readings, Readings::default());
        assert!(own.pass.highest_level().is_none() && own.pass.max.is_none());

        bench.stand(4096, &silence);
        bench.tell(|news| own.hear(news, Open::default()));
        assert_eq!(own.readings, Readings::default());
    }

    #[test]
    fn gold_is_only_what_the_limiter_takes_away() {
        for db in [-22., -8.] {
            let sound = tone_at(db, 15_000.);
            let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &[(CEILING, -14.)]));
            let mut open = Bench::new(Effect::Limiter, &values(DEVICE, &[(CEILING, 0.)]));
            let mut own = Limiter::default();
            bench.play(24_000, &sound, None);
            open.play(24_000, &sound, None);
            bench.tell(|news| own.hear(news, Open::default()));
            let limited = peak(&bench.play(24_000, &sound, None));
            let unlimited = peak(&open.play(24_000, &sound, None));
            let loss = unlimited - limited;
            bench.tell(|news| own.hear(news, Open::default()));

            // Draw the second beat, where the device has settled.
            let draw = |piece: &Piece<4>, b| trace(piece, b, 3., true);
            let pictures = own.pass.drawn(HISTORY, Vec::new(), &[], draw, true);
            let b = Rect::new(Pos::default(), size(px(HISTORY.2 / 8.), px(HISTORY.3)));
            let shapes = (pictures[2].draw)(b);
            let tint: gpui::Background = look::signal(true, look::GOLD).opacity(0.82).into();
            let gold = shapes.iter().find(|(_, ink)| *ink == tint);
            assert_eq!(gold.is_some(), db == -8.);
            assert_eq!(gold.is_some(), loss > 0.1);
            if let Some(gold) = gold {
                let points = drawing::places(gold);
                let middle = points
                    .iter()
                    .filter(|p| p.x > b.size.width * 0.1 && p.x < b.size.width * 0.9);
                assert!(middle.clone().count() > 100);
                for a in middle {
                    let height = points
                        .iter()
                        .filter(|b| a.x == b.x)
                        .map(|b| f64::from((a.y - b.y).abs() / px(HISTORY.3)));
                    let shown = height.fold(0., f64::max) * f64::from(SEEN);
                    assert!((shown - loss).abs() < 0.1, "drawn {shown}, played {loss}");
                }
            }
        }
    }

    #[gpui::test]
    fn the_ceiling_never_stretches_the_scale(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(INPUT_GAIN, -24.), (CEILING, -24.)]);
        settle(cx);
        let before = scale(&panels, cx);
        assert_eq!(before, -18.);
        test_parts::set(&panels, DEVICE, &[(INPUT_GAIN, -24.), (CEILING, 0.)], cx);
        settle(cx);
        assert_eq!(scale(&panels, cx), before);
        let gain = center(cx, grip(INPUT_GAIN)).y;
        let ceiling = center(cx, grip(CEILING)).y;
        assert_eq!(gain - ceiling, px(48.));
    }

    #[gpui::test]
    fn input_gain_keeps_the_scale_still_until_the_hand_lets_go(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(INPUT_GAIN, 4.)]);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        settle(cx);
        assert_eq!(scale(&panels, cx), 9.);
        let from = center(cx, grip(INPUT_GAIN));
        let to = from - point(px(0.), px(32.));
        let left = MouseButton::Left;
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        settle(cx);
        assert_eq!(center(cx, grip(INPUT_GAIN)), to);
        assert_eq!(scale(&panels, cx), 9.);
        cx.simulate_mouse_up(to, left, none);
        for _ in 0..4 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|w, cx| w.simulate_next_frame(cx));
            paint(cx);
        }
        let midway = scale(&panels, cx);
        assert!(9. < midway && midway < 15.);
        let at = center(cx, grip(INPUT_GAIN));
        cx.simulate_mouse_down(at, left, none);
        settle(cx);
        assert_eq!(scale(&panels, cx), midway);
        assert_eq!(center(cx, grip(INPUT_GAIN)), at);
        cx.simulate_mouse_up(at, left, none);
        settle(cx);
        assert_eq!(scale(&panels, cx), 15.);
    }

    #[gpui::test]
    fn every_grip_stays_under_the_hand(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(INPUT_GAIN, 4.), (CEILING, -6.)]);
        let params = parameters(&panels, cx);
        let left = MouseButton::Left;
        let none = Modifiers::none();
        for (id, gain, value, by, pinned) in [
            (INPUT_GAIN, 4., 4., -16., false),
            (CEILING, 4., -6., 16., false),
            (CEILING, 24., -6., -16., true),
            (INPUT_GAIN, -24., -24., -16., true),
        ] {
            if id == INPUT_GAIN && pinned {
                let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &[(INPUT_GAIN, 24.)]));
                bench.play(24_000, &tone(-6.), None);
                tell(&panels, &bench, cx);
            }
            test_parts::set(&panels, DEVICE, &[(INPUT_GAIN, gain), (CEILING, -6.)], cx);
            settle(cx);
            let before = cx.read(|cx| params.read(cx).values().clone());
            let from = center(cx, grip(id));
            let to = from + point(px(0.), px(by));
            cx.simulate_mouse_down(from, left, none);
            cx.simulate_mouse_move(to, left, none);
            paint(cx);
            let place = if pinned { from } else { to };
            assert_eq!(center(cx, grip(id)), place);
            let mut expected = before;
            expected.insert(id, value - f64::from(by / 8.));
            assert_eq!(cx.read(|cx| params.read(cx).values().clone()), expected);
            cx.simulate_mouse_up(to, left, none);
        }
    }

    #[gpui::test]
    fn the_loudness_stays_after_a_stop_and_goes_on(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let mut bench = Bench::new(Effect::Limiter, &BTreeMap::new());
        let bar = |cx: &mut VisualTestContext| {
            paint(cx);
            state(&panels, cx, |panel, _, cx| {
                let of = panel.family.as_ref().unwrap().1.read(cx).kept.made_of(BAR);
                [of[0], of[1]]
            })
        };
        bench.play(4 * 48_000, &tone(-16.), None);
        tell(&panels, &bench, cx);
        let first = shown_loudness(&panels, cx).0;
        assert!(first.short_term.is_some() && first.momentary.is_some());
        assert!(bar(cx)[0] > 0. && bar(cx)[1] > 0.);
        bench.stand(4 * 48_000, &|_| [0.; 2]);
        tell(&panels, &bench, cx);
        assert_eq!(shown_loudness(&panels, cx).0, first);
        assert_eq!(bar(cx), [0., -1.]);
        bench.play(4 * 48_000, &tone(-7.), None);
        tell(&panels, &bench, cx);
        let next = shown_loudness(&panels, cx).0;
        assert!(next.integrated.unwrap() > first.integrated.unwrap());
        assert!(next.integrated.unwrap() + 1. < next.momentary.unwrap());
        assert!(next.short_term.unwrap() > first.short_term.unwrap());
        assert!(next.peak.unwrap() > first.peak.unwrap());
        assert!(bar(cx)[0] > 0.);
    }

    #[gpui::test]
    fn live_limiting_shows_reduction_and_leaves_the_song_readings_alone(cx: &mut TestAppContext) {
        let changes = [(INPUT_GAIN, 0.), (CEILING, -12.)];
        let (panels, cx) = open(cx, &changes);
        let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &changes));
        panels.update(cx, |p, cx| bench.show(8., (&tone(-18.), None), 7, p, cx));
        paint(cx);
        settle(cx);
        let song = shown_loudness(&panels, cx);
        let Readings {
            integrated,
            short_term,
            momentary,
            peak,
        } = song.0;
        assert!(
            [integrated, short_term, momentary, peak]
                .into_iter()
                .all(|db| db.is_some())
        );
        assert_eq!(song.1, Some(0.));
        let highest = state(&panels, cx, |_, own, _| own.pass.highest_level().unwrap());
        let top = scale(&panels, cx);

        bench.stand(9_600, &silence);
        tell(&panels, &bench, cx);
        assert!(state(&panels, cx, |_, own, _| own.pass.now.is_none()));
        // This much input would also raise the top of the scale if it entered the history.
        bench.stand(48_000, &tone(4.));
        tell(&panels, &bench, cx);
        paint(cx);
        settle(cx);
        assert!(cx.debug_bounds("reduction").is_some());
        state(&panels, cx, |_, own, _| {
            let now = own.pass.now.unwrap();
            assert!(now.level > 3. && now.most > 14.);
            assert_eq!(own.pass.highest_level(), Some(highest));
        });
        assert_eq!(shown_loudness(&panels, cx), song);
        assert_eq!(scale(&panels, cx), top);
    }

    #[gpui::test]
    fn a_count_in_leaves_the_loudness_of_the_song_alone(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &[]));
        panels.update(cx, |p, cx| bench.show(8., (&tone(-18.), None), 7, p, cx));
        let song = shown_loudness(&panels, cx).0;
        assert!(song.short_term.is_some() && song.momentary.is_some());
        // Record is so soon after Stop that no picture came between them.
        bench.count_in(48_000, &tone(-3.));
        tell(&panels, &bench, cx);
        assert_eq!(shown_loudness(&panels, cx).0, song);
        assert!(state(&panels, cx, |_, own, _| own.pass.now.is_some()));
    }

    fn play_loud(panels: &Entity<Panels>, cx: &mut VisualTestContext) -> Bench {
        let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &[(CEILING, -14.)]));
        panels.update(cx, |p, cx| bench.show(7., (&tone(-7.), None), 7, p, cx));
        paint(cx);
        let (readings, max) = shown_loudness(panels, cx);
        assert!(readings.integrated.is_some() && readings.peak.is_some());
        assert!(readings.momentary.is_some() && readings.short_term.is_some());
        assert!(max.unwrap() > 5.);
        bench
    }

    #[gpui::test]
    fn reset_clears_the_four_readings_and_not_max(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(CEILING, -14.)]);
        let mut bench = play_loud(&panels, cx);
        let (_, max) = shown_loudness(&panels, cx);
        let highest = state(&panels, cx, |_, own, _| own.pass.highest_level());
        let mut events = cx.events(&panels);
        click(cx, "reset-loudness");
        assert_eq!(
            events.try_recv().unwrap(),
            PanelEvent::RestartLoudness { slot: 7 }
        );
        assert_eq!(shown_loudness(&panels, cx), (Readings::default(), max));
        assert_eq!(
            state(&panels, cx, |_, own, _| own.pass.highest_level()),
            highest
        );

        bench.controls.restart_loudness();
        tell(&panels, &bench, cx);
        assert_eq!(shown_loudness(&panels, cx), (Readings::default(), max));
        bench.play(48_000, &tone(-18.), None);
        tell(&panels, &bench, cx);
        assert!(shown_loudness(&panels, cx).0.integrated.is_some());
    }

    #[gpui::test]
    fn max_clears_only_max(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(CEILING, -14.)]);
        play_loud(&panels, cx);
        let (readings, _) = shown_loudness(&panels, cx);
        let highest = state(&panels, cx, |_, own, _| own.pass.highest_level());
        let mut events = cx.events(&panels);
        click(cx, "max");
        assert_eq!(shown_loudness(&panels, cx), (readings, None));
        assert_eq!(
            state(&panels, cx, |_, own, _| own.pass.highest_level()),
            highest
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_curve_on_delta_brings_the_notice_and_takes_it_away(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        for delta in [1., 0.] {
            let bench = Bench::new(Effect::Limiter, &values(DEVICE, &[(DELTA, delta)]));
            tell(&panels, &bench, cx);
            cx.run_until_parked();
            let has_notice = cx.debug_bounds("monitor-notice").is_some();
            assert_eq!(has_notice, delta == 1.);
        }
    }

    #[gpui::test]
    fn only_the_beat_of_now_is_drawn_again_and_at_rest_nothing(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(INPUT_GAIN, 4.)]);
        settle(cx);
        let live = state(&panels, cx, |panel, _, _| {
            panel.family.as_ref().unwrap().1.clone()
        });
        let mut before = [0; ALL];
        let mut made = |cx: &mut VisualTestContext| -> Vec<usize> {
            paint(cx);
            let kept = |n| cx.read(|cx| live.read(cx).kept.times_made(n));
            assert_eq!(kept(ALL), 0);
            let now = std::array::from_fn(kept);
            let last = std::mem::replace(&mut before, now);
            (0..ALL).filter(|&n| now[n] != last[n]).collect()
        };
        assert_eq!(made(cx).len(), ALL);
        let changes = [(INPUT_GAIN, 4.), (CEILING, -4.)];
        test_parts::set(&panels, DEVICE, &changes, cx);
        assert_eq!(made(cx), [CEILING_LINE]);

        let mut bench = Bench::new(Effect::Limiter, &values(DEVICE, &changes));
        tell(&panels, &bench, cx);
        assert!(!made(cx).is_empty());
        bench.at = 30_000;
        bench.play(1_600, &tone(-16.), None);
        tell(&panels, &bench, cx);
        assert!(made(cx).contains(&HEAD));
        bench.play(1_600, &tone(-18.), None);
        tell(&panels, &bench, cx);
        assert_eq!(made(cx), [2, HEAD]);
        bench.stand(9_600, &silence);
        tell(&panels, &bench, cx);
        assert!(made(cx).contains(&HEAD));
        for _ in 0..10 {
            bench.stand(1_600, &silence);
            tell(&panels, &bench, cx);
            assert!(made(cx).is_empty());
        }
        assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
    }

    #[gpui::test]
    fn a_pull_that_escape_ends_leaves_no_step(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(INPUT_GAIN, 4.), (CEILING, -6.)]);
        let params = parameters(&panels, cx);
        let before = cx.read(|cx| params.read(cx).values().clone());
        let left = MouseButton::Left;
        let none = Modifiers::none();
        for id in [INPUT_GAIN, CEILING] {
            let mut events = cx.events(&panels);
            let from = center(cx, grip(id));
            let to = from + point(px(0.), px(16.));
            cx.simulate_mouse_down(from, left, none);
            cx.simulate_mouse_move(to, left, none);
            assert_ne!(cx.read(|cx| params.read(cx).value(id)), before[&id]);
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            cx.simulate_mouse_up(to, left, none);
            paint(cx);
            assert_eq!(cx.read(|cx| params.read(cx).values().clone()), before);
            let mut last = None;
            while let Ok(event) = events.try_recv() {
                assert!(!matches!(&event, PanelEvent::Turn { finished: true, .. }));
                last = Some(event);
            }
            assert_eq!(
                last,
                Some(PanelEvent::LetGo {
                    slot: 7,
                    knobs: vec![id]
                })
            );
        }
    }

    fn looks() -> [Look; 2] {
        [
            Look::default(),
            Look {
                values: &[(INPUT_GAIN, 24.), (LOOKAHEAD, 1.), (DELTA, 1.)],
                ..Look::default()
            },
        ]
    }

    #[gpui::test]
    fn every_number_of_the_limiter_has_one_home(cx: &mut TestAppContext) {
        const TEST: &str =
            "effect_panel::dynamics::limiter::tests::every_number_of_the_limiter_has_one_home";
        homes::every_number_has_one_home(TEST, DEVICE, &LIMITER, &looks(), cx);
    }

    #[gpui::test]
    fn nothing_of_the_limiter_vanishes_without_retina(cx: &mut TestAppContext) {
        homes::nothing_vanishes_without_retina(DEVICE, &LIMITER, &looks(), cx);
    }

    #[gpui::test]
    fn the_words_fit_in_both_languages(cx: &mut TestAppContext) {
        const TEST: &str =
            "effect_panel::dynamics::limiter::tests::the_words_fit_in_both_languages";
        if !in_each_language(TEST, &["en", "zh-Hans"]) {
            return;
        }
        let (_, cx) = open(cx, &[(DELTA, 1.)]);
        let fits = |name: &str, needed, room: f32| {
            assert!(
                needed <= room * 0.95,
                "{name} needs {needed} and has {room}"
            );
        };
        for (button, name, inset) in [
            ("knob-3", t!("Auto Release"), 0.),
            ("knob-28", t!("Delta"), 10.),
            ("reset-loudness", t!("Reset"), 10.),
        ] {
            fits(name, width(name, 11.), room(button, cx) - 2. * inset);
        }
        let choices = Effect::Limiter.parameter(LOOKAHEAD).unwrap();
        for n in 0..2 {
            let name = crate::widgets::parameters::value_of(choices, choices.value_of(n));
            fits(
                &name,
                width(&name, 11.),
                room(&format!("tab-26-{n}"), cx) - 10.,
            );
        }
        for name in stats() {
            fits(name, width(name, 11.), 81.);
        }
        fits(t!("Lookahead"), width(t!("Lookahead"), 11.), 91.);
        fits(t!("Integrated"), width(t!("Integrated"), 11.), 122.);
        fits(t!("Loudness"), width(t!("Loudness"), 13.), 185.);
        fits("true peak with its unit", width("−120.0 dB", 12.), 72.);
        fits(
            "integrated with its unit",
            width("−70.0", 26.) + 4. + width(t!("LUFS"), 11.),
            122.,
        );
        let notice = t!("Everyone hears Delta");
        let beside = reduction_frame(LAYOUT).0 - 8. - LAYOUT.stage_end().0;
        fits(notice, width(notice, 11.) + 40., beside);
        let max = t!("Max");
        fits(max, width(max, 12.) + width("−48.0 dB", 12.) + 12., 101.);
    }
}
