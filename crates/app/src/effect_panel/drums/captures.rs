//! The pictures of `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use moss_project_session::Instrument;

const FACE: Face = Face::Instrument(Instrument::Drums);

/// One part of the Studio kit, which is the first one.
macro_rules! part {
    ($part:expr) => {
        |panels, data, cx| {
            let open = Open {
                part: Some($part),
                ..Open::default()
            };
            show(panels, data, "Studio", open, cx)
        }
    };
}

const fn large(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(FACE, super::LARGE, &DRUMS)
    }
}

const fn small(capture: FamilyCapture) -> FamilyCapture {
    FamilyCapture {
        layout: super::LOW,
        ..capture
    }
}

const PLAIN: FamilyCapture =
    large(|panels, data, cx| show(panels, data, "Studio", Open::default(), cx));
const MIXER: FamilyCapture = large(|panels, data, cx| {
    let open = Open {
        page: MIX,
        ..Open::default()
    };
    show(panels, data, "Studio", open, cx)
});
const PRESETS: FamilyCapture = FamilyCapture {
    browse: true,
    ..FamilyCapture::new(FACE, super::LARGE, &DRUMS)
};
const LAYERS: FamilyCapture = large(part!(0));
const SHAPE: FamilyCapture = large(part!(1));
const RESPONSE: FamilyCapture = large(part!(2));
const KIT: FamilyCapture = large(part!(3));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-drums", PLAIN),
    ("effect-drums-small", small(PLAIN)),
    ("effect-drums-mix", MIXER),
    ("effect-drums-small-mix", small(MIXER)),
    ("effect-drums-presets", PRESETS),
    ("effect-drums-layers", LAYERS),
    ("effect-drums-small-layers", small(LAYERS)),
    ("effect-drums-shape", SHAPE),
    ("effect-drums-small-shape", small(SHAPE)),
    ("effect-drums-response", RESPONSE),
    ("effect-drums-small-response", small(RESPONSE)),
    ("effect-drums-kit", KIT),
    ("effect-drums-small-kit", small(KIT)),
    (
        "effect-drums-sub-trap",
        large(|panels, data, cx| show(panels, data, "Sub Trap", Open::default(), cx)),
    ),
    (
        "effect-drums-deep-room",
        large(|panels, data, cx| show(panels, data, "Deep Room", pad(1), cx)),
    ),
    (
        "effect-drums-tin-roof",
        large(|panels, data, cx| show(panels, data, "Tin Roof", pad(3), cx)),
    ),
];

fn pad(pad: u128) -> Open {
    Open {
        chosen: Some(pad),
        ..Open::default()
    }
}

/// This kit, with this pad and page.
fn show(panels: &mut Panels, mut data: PanelData, kit: &str, open: Open, cx: &mut Context<Panels>) {
    let mut kits = FACE.presets().iter();
    let kit = kits.find(|it| it.name == kit).expect("a factory kit");
    data.sound = kit.to_sound().expect("a factory kit is whole");
    data.values.extend(&data.sound.knobs);
    panels.set_data(vec![data], cx);
    let panel = panels.get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| panel.show(open, cx));
}
