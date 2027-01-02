//! Panel data for captures and a window frame for tests.

use super::*;
#[cfg(test)]
use gpui::{TestAppContext, VisualTestContext};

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

/// A window with nothing in it, for tests that bring their own controls.
#[cfg(test)]
pub(in crate::effect_panel) const EMPTY: Family = Family {
    sizes: |_| &[Layout::LARGE, Layout::LOW],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage: |_, _, _| div(),
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    live: || Box::new(Still),
    sketch: |_, _| sketch::Sketch::default(),
    own: None,
};

#[cfg(test)]
struct Still;

#[cfg(test)]
impl Alive for Still {
    fn pictures(&self, _: &Shown, _: Layout) -> Vec<live::Picture> {
        Vec::new()
    }
}

#[cfg(test)]
pub(in crate::effect_panel) fn open_window<'a>(
    cx: &'a mut TestAppContext,
    device: Face,
    family: &'static Family,
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let data = data(device, 7, sound);
        let mut panels = Panels::default();
        panels.open_as(data, Some(family), cx);
        panels
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    (panels, cx)
}
