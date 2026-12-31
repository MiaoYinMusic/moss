//! Small example panels for hidden captures and tests of the preset browser.

use super::*;
use crate::widgets::parameters::value_of;
use live::{Picture, Wants};
use parts::look::{Ring, Slot, Way, grip_at, knob_row, named_knob_row};
use pull::Pull;
use sketch::{Ink, Sketch};

pub(in crate::effect_panel) const NARROW: Family = Family {
    sizes: |_| const { &[Layout::NARROW.with_preset_width(228.)] },
    stage: gain_stage,
    cards: |panel, layout, cx| {
        let params = panel.parameters.read(cx);
        div().child(knob_row(
            layout.knobs(),
            n!("Gain"),
            params,
            !panel.data.bypassed,
            [(0, Ring::Large), (1, Ring::Middle), (2, Ring::Middle)],
        ))
    },
    notes: |_| BTreeMap::new(),
    live: || Box::new(Gain::default()),
    sketch: |values, size| Sketch::wave(&gain_sketch(values), size),
    ..example::REVERB
};

/// The level of the second drum. A number in the title has no knob below, because both would be one
/// stop for Tab.
const TITLE_LEVEL: u16 = 2108;

pub(in crate::effect_panel) const DRUMS: Family = Family {
    sizes: |_| &[Layout::LARGE, Layout::LOW],
    title: |panel, _, cx| {
        let width = 218.;
        vec![(
            (623., 5., width, 24.),
            panel.title_level(TITLE_LEVEL, n!("Level"), width, (width - 157., 100.), cx),
        )]
    },
    stage: drums_stage,
    cards: drums_cards,
    notes: |_| BTreeMap::new(),
    live: || Box::new(Still),
    sketch: drum_sketch,
    ..example::REVERB
};

/// Asks nothing and draws nothing.
pub(super) struct Still;

impl Alive for Still {
    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

#[derive(Default, PartialEq)]
struct Gain {
    input: [f32; 2],
    output: [f32; 2],
}

impl Alive for Gain {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let now = Self {
            input: news.meters.input,
            output: news.meters.output,
        };
        let changed = *self != now;
        *self = now;
        Wants::pictures(changed)
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        gain_pictures(shown, layout)
    }
}

pub(in crate::effect_panel) fn data(effect: Face, slot: u128, sound: Sound) -> PanelData {
    let track = match effect {
        Face::Instrument(Instrument::Drums) => t!("Beat"),
        Face::Fx(Effect::Gain) => t!("Guitar"),
        _ => t!("Vocals"),
    };
    PanelData {
        slot,
        effect,
        zones: vec![],
        track: track.into(),
        side_chain: None,
        bypassed: false,
        values: sound.knobs.clone(),
        automated: BTreeSet::from([2]),
        wave: WaveView::default(),
        sound,
        is_tried: false,
        fitted: Vec::new(),
    }
}

/// Where the shape of the width stands.
fn width_plot(layout: Layout) -> Frame {
    let (x, y, width, _) = layout.stage();
    (x + width * 0.6, y + 26., width * 0.32, 82.)
}

fn gain_stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (x, y, _, _) = layout.stage();
    let (left, top, wide, high) = width_plot(layout);
    let end = 0.5 - 0.45 * params.value(2) as f32 / 200.;
    let pull = Pull::new("gain-width".into(), None, Some((2, 0.45 * high)));
    let grip = grip_at(params, point(px(wide), px(end * high)), Way::Round, pull);
    let gain = value_of(params.parameter(0), params.value(0));
    div()
        .child(area(left, top, wide, high).child(grip))
        .child(area(x + 22., y + 49., 64., 20.).child(parts::heading(t!("Input"))))
        .child(area(x + 105., y + 49., 64., 20.).child(parts::heading(t!("Change"))))
        .child(area(x + 187., y + 49., 64., 20.).child(parts::heading(t!("Output"))))
        .child(
            area(x + 105., y + 74., 76., 28.)
                .text_size(px(19.))
                .text_color(look::signal(!panel.data.bypassed, look::GREEN))
                .child(gain),
        )
}

fn gain_pictures(shown: &Shown, layout: Layout) -> Vec<Picture> {
    let (x, y, _, _) = layout.stage();
    let meter = |x, levels: [f32; 2], color| Picture {
        at: (x, y + 71., 64., 36.),
        of: levels.map(f64::from).to_vec(),
        draw: Box::new(move |b| {
            levels
                .into_iter()
                .enumerate()
                .filter_map(|(n, level)| {
                    let start = b.origin + point(px(0.), px(7. + 15. * n as f32));
                    let end = start + point(b.size.width * level.clamp(0., 1.).sqrt(), px(0.));
                    drawing::straight(&[start, end], 4., color)
                })
                .collect()
        }),
    };
    let width_value = shown.values[&2];
    let sketch = gain_sketch(shown.values);
    let green = look::signal(shown.is_on, look::GREEN);
    vec![
        meter(x + 22., shown.meters.input, theme::text_dim()),
        meter(x + 187., shown.meters.output, green),
        Picture {
            at: width_plot(layout),
            of: vec![width_value],
            draw: Box::new(move |b| {
                let points = sketch
                    .iter()
                    .enumerate()
                    .map(|(n, &value)| {
                        b.origin
                            + point(
                                b.size.width * n as f32 / 2.,
                                b.size.height * (0.5 - 0.45 * value),
                            )
                    })
                    .collect::<Vec<_>>();
                drawing::straight(&points, 1.8, green).into_iter().collect()
            }),
        },
    ]
}

fn gain_sketch(values: &BTreeMap<u16, f64>) -> Vec<f32> {
    let width = (values[&2] / 200.) as f32;
    vec![width, -width, width]
}

fn drums_stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (x, y, _, _) = layout.stage();
    let values = panel.parameters.read(cx).values();
    let pads = [n!("Kick"), n!("Snare"), n!("Rim"), n!("Clap")];
    div().children(pads.into_iter().enumerate().map(|(i, name)| {
        let color = look::signal(!panel.data.bypassed, look::GREEN);
        let shape = pad_sketch(values, i as u16);
        area(x + 10. + i as f32 * 105., y + 60., 99., 83.)
            .bg(theme::control())
            .rounded(px(6.))
            .p(px(6.))
            .child(parts::heading(name.look_up()))
            .child(drawing::sketch(&shape, color).w_full().h(px(52.)))
    }))
}

fn drums_cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let dials = [2100, 2101, 2102, 2103, 2104].map(|id| {
        let slot = Slot::new(id, Ring::Small);
        if id == 2103 { slot.level() } else { slot }
    });
    div()
        .child(named_knob_row(
            layout.knobs(),
            n!("Kick"),
            params,
            on,
            dials,
        ))
        .child(
            parts::look::lit_card(layout.cards(), n!("Room"))
                .p(px(8.))
                .child(parts::heading(t!("Room"))),
        )
}

/// How four drums die away.
fn drum_sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let pad = width / 4.;
    (0..4).fold(Sketch::default(), |sketch, n| {
        let decay = (values[&(2101 + 5 * n)] / 100.) as f32;
        let level = |t: f32| 0.45 * height * (1. - t).powf(2. / decay);
        let side = |i: u8, sign: f32| {
            let t = f32::from(i) / 9.;
            (
                pad * (f32::from(n) + 0.9 * t),
                0.5 * height + sign * level(t),
            )
        };
        let above = (0..10).map(|i| side(i, -1.));
        let below = (0..10).rev().map(|i| side(i, 1.));
        sketch.surface(above.chain(below).collect(), Ink::Front)
    })
}

fn pad_sketch(values: &BTreeMap<u16, f64>, pad: u16) -> Vec<f32> {
    let id = 2100 + 5 * pad;
    let decay = (values[&(id + 1)] / 100.) as f32;
    let tone = values[&(id + 2)] as f32 / 100.;
    (0..20)
        .map(|i| {
            let t = i as f32 / 19.;
            (t * (56. + 40. * tone)).sin() * (1. - t).powf(2. / decay)
        })
        .collect()
}

/// The pictures of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::{FamilyCapture, press_tab};

    const DRUM_KIT: Face = Face::Instrument(Instrument::Drums);

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        (
            "effect-family-drums",
            FamilyCapture {
                browse: true,
                ..FamilyCapture::new(DRUM_KIT, Layout::LOW, &DRUMS)
            },
        ),
        (
            "effect-family-level",
            FamilyCapture {
                input: Some(tab_to_level),
                ..FamilyCapture::new(DRUM_KIT, Layout::LARGE, &DRUMS)
            },
        ),
        (
            "effect-family-narrow",
            FamilyCapture {
                browse: true,
                ..FamilyCapture::new(Face::Fx(Effect::Gain), Layout::NARROW, &NARROW)
            },
        ),
    ];

    fn tab_to_level(_: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        press_tab(w, cx);
        press_tab(w, cx);
    }
}
