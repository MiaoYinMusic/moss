//! Small example panels for hidden captures and tests of the preset browser.

use super::*;
use crate::widgets::parameters::value_of;
pub(in crate::effect_panel) use drums::DRUMS;
use live::{Picture, Wants};
use parts::look::{Ring, Way, grip_at, knob_row};
use pull::Pull;
use sketch::Sketch;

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

/// A window with nothing in it, for tests that need only its frame.
#[cfg(test)]
pub(in crate::effect_panel) const EMPTY: Family = Family {
    sizes: |_| &[Layout::LARGE, Layout::LOW],
    title: |_, _, _| vec![],
    stage: |_, _, _| div(),
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    live: || Box::new(Still),
    sketch: |_, _| Sketch::default(),
    ..example::REVERB
};

/// Asks nothing and draws nothing.
#[cfg(test)]
pub(super) struct Still;

#[cfg(test)]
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
        turns: vec![],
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
