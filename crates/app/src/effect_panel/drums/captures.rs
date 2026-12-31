//! The pictures of `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use family::live::{Ask, News};
use moss_project_session::Instrument;
use moss_project_session::drums::View;
use parts::over::Card;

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
const MIXER: FamilyCapture =
    large(|panels, data, cx| show(panels, data, "Studio", pad_in_mix(0), cx));
const PRESETS: FamilyCapture = FamilyCapture {
    browse: true,
    ..FamilyCapture::new(FACE, super::LARGE, &DRUMS)
};
const LAYERS: FamilyCapture = large(part!(0));
const SHAPE: FamilyCapture = large(part!(1));
const RESPONSE: FamilyCapture = large(part!(2));
const KIT: FamilyCapture = large(part!(3));

const PLAYING: FamilyCapture = large(|panels, data, cx| {
    show(panels, data, "Studio", Open::default(), cx);
    play(panels, cx);
});
const SOUNDS: FamilyCapture = FamilyCapture {
    input: Some(|panels, w, cx| open_card(panels, &sounds::SOUNDS, w, cx)),
    ..PLAIN
};
const KITS: FamilyCapture = FamilyCapture {
    input: Some(|panels, w, cx| open_card(panels, &sounds::KITS, w, cx)),
    ..PLAIN
};
const HAND: FamilyCapture = large(|panels, data, cx| {
    show(panels, data, "Studio", Open::default(), cx);
    give_to_anna(panels, cx);
});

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
    ("effect-drums-playing", PLAYING),
    ("effect-drums-small-playing", small(PLAYING)),
    (
        "effect-drums-mix-playing",
        large(|panels, data, cx| {
            show(panels, data, "Studio", pad_in_mix(1), cx);
            play(panels, cx);
        }),
    ),
    ("effect-drums-sounds", SOUNDS),
    ("effect-drums-small-sounds", small(SOUNDS)),
    ("effect-drums-kits", KITS),
    ("effect-drums-small-kits", small(KITS)),
    (
        "effect-drums-menu",
        FamilyCapture {
            input: Some(|panels, _, cx| {
                let panel = panels.read(cx).get(1).expect("the window").panel.clone();
                panel.update(cx, |panel, cx| {
                    sounds::copy_pad(panel, 0, cx);
                    panel.open_menu_of(&name_of_pad(1), cx);
                });
            }),
            ..PLAIN
        },
    ),
    ("effect-drums-hand", HAND),
    ("effect-drums-small-hand", small(HAND)),
    (
        "effect-drums-mix-hand",
        large(|panels, data, cx| {
            show(panels, data, "Studio", pad_in_mix(0), cx);
            give_to_anna(panels, cx);
        }),
    ),
    (
        "effect-drums-off",
        large(|panels, mut data, cx| {
            data.bypassed = true;
            show(panels, data, "Studio", Open::default(), cx);
        }),
    ),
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

fn pad_in_mix(chosen: u128) -> Open {
    Open {
        page: MIX,
        ..pad(chosen)
    }
}

/// One hand holds only one or two numbers, but this shows each place where one sees it.
fn give_to_anna(panels: &mut Panels, cx: &mut Context<Panels>) {
    let of = |pad: usize, of: Of| knobs_of_pad(pad)[of as usize];
    let held = [
        of(0, Of::Decay),
        of(0, Of::Strike),
        of(0, Of::Sound),
        of(5, Of::Tune),
        of(9, Of::Room),
        of(10, Of::Level),
        GLUE,
        KIT_LEVEL,
        LO_FI,
    ];
    let hands = held.map(|id| ((1, id), "Anna".into()));
    panels.set_hands(hands.into(), cx);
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

fn open_card(panels: &Entity<Panels>, card: &'static Card, w: &mut Window, cx: &mut App) {
    let panel = panels.read(cx).get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| panel.toggle_card(card, w, cx));
}

/// Three pads were struck a little after each other.
fn play(panels: &mut Panels, cx: &mut Context<Panels>) {
    struct Struck(u32);
    impl Ask for Struck {
        fn drums(&self) -> Option<View> {
            let mut view = View::default();
            let hits = [(0, 104, 0.06, 0.6), (4, 80, 0.02, 0.2), (7, 112, 0.1, 0.35)];
            for (pad, velocity, age, level) in hits {
                view.hits[pad] = self.0;
                view.velocities[pad] = velocity;
                view.ages[pad] = age;
                view.levels[pad] = level;
            }
            view.reduction = 2.1;
            Some(view)
        }
    }
    let heard = BTreeMap::new();
    for hits in 0..2 {
        let news = News {
            ask: &Struck(hits),
            ..News::quiet(&heard)
        };
        panels.hear(1, &news, cx);
    }
}
