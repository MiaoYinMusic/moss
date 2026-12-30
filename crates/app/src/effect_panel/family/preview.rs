//! Small example panels for hidden captures and tests of the preset browser.

use super::*;
use parts::look::{Ring, knob_row};

pub(in crate::effect_panel) const SMALL: Family = Family {
    sizes: &[Layout::SMALL],
    ..example::REVERB
};

pub(in crate::effect_panel) const DRUMS: Family = Family {
    sizes: &[Layout::DRUMS, Layout::LOW_DRUMS],
    stage: drums_stage,
    cards: drums_cards,
    pictures: |_, _| Vec::new(),
    sketch: drum_sketch,
};

pub(in crate::effect_panel) fn data(effect: Face, slot: u128, sound: Sound) -> PanelData {
    let track = match effect {
        Face::Instrument(Instrument::Drums) => t!("Beat"),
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
        fitted: Vec::new(),
    }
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
    let dials = [2100, 2101, 2102, 2103, 2104].map(|id| (id, Ring::Small));
    div()
        .child(knob_row(layout.knobs(), n!("Kick"), params, on, &dials))
        .child(
            parts::look::lit_card(layout.cards(), n!("Room"))
                .p(px(8.))
                .child(parts::heading(t!("Room"))),
        )
}

fn drum_sketch(values: &BTreeMap<u16, f64>) -> Vec<f32> {
    (0..4).flat_map(|i| pad_sketch(values, i)).collect()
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
