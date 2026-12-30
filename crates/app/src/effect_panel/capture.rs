//! Save pictures of example panels of Moss's own effects.

use super::*;
use crate::offline_session::TempProfile;
use gpui::HeadlessAppContext;
use moss_project_model::{BuiltIn, Device, Editor, TrackKind};
use moss_project_session::Profile;
use moss_project_session::instrument_presets::{InstrumentPresets, load};
use std::process::ExitCode;

pub(crate) fn capture(show: &str, args: &crate::args::Args) -> ExitCode {
    match preview(show, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Capture failed. {error}");
            ExitCode::FAILURE
        }
    }
}

fn preview(show: &str, args: &crate::args::Args) -> Result<(), String> {
    let Some((path, delay)) = args.capture.as_ref().filter(|_| args.mute) else {
        return Err("Use --mute --capture PATH 0 with --show.".into());
    };
    let effect = Effect::ALL
        .iter()
        .copied()
        .find(|e| show == format!("effect-{}", e.name().to_lowercase()));
    let family = match show {
        "effect-family" | "effect-family-presets" => Some((
            Face::Fx(Effect::Reverb),
            Layout::EFFECT,
            &family::example::REVERB,
        )),
        "effect-family-drums" => Some((
            Face::Instrument(Instrument::Drums),
            Layout::LOW_DRUMS,
            &family::preview::DRUMS,
        )),
        "effect-family-small" => Some((
            Face::Fx(Effect::Reverb),
            Layout::SMALL,
            &family::preview::SMALL,
        )),
        _ => None,
    };
    if effect.is_none() && family.is_none() {
        return Err("Choose effect-family, effect-family-presets, effect-family-drums, effect-family-small or an effect name such as effect-reverb.".into());
    }
    let browse = family.is_some() && show != "effect-family";
    let temp = family.map(|_| TempProfile::new()).transpose()?;
    let profile = temp
        .as_ref()
        .map(|temp| Profile::open(temp.folder()))
        .transpose()
        .map_err(|error| error.to_string())?;
    let sound = match (family, &profile) {
        (Some((device, _, _)), Some((profile, _))) => picture_sound(device, browse, profile)?,
        _ => Sound::default(),
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    if let Some((profile, _)) = &profile {
        cx.update(|cx| library::install(profile, cx));
    }
    let extent = family
        .map(|(_, layout, _)| layout.extent())
        .or_else(|| effect.map(|effect| dimensions(Face::Fx(effect))))
        .expect("a capture has a panel");
    let overhead = if family.is_some() {
        BELOW_TITLE_ROW + 24.
    } else {
        32.
    };
    let window = cx
        .open_window(
            size(extent.width + px(32.), extent.height + px(overhead)),
            |_, cx| {
                cx.new(|cx| match effect {
                    Some(effect) => example(effect, cx),
                    None => {
                        let (device, _, family) = family.expect("a family capture");
                        let mut panels = Panels::default();
                        let data = family::preview::data(device, 1, sound);
                        panels.open_as(data, Some(family), cx);
                        readings(&mut panels, cx);
                        panels
                    }
                })
            },
        )
        .map_err(|e| e.to_string())?;
    if browse {
        cx.update_window(window.into(), |view, w, cx| {
            if let Ok(panels) = view.downcast::<Panels>() {
                panels.update(cx, |panels, cx| panels.search(w, cx));
            }
        })
        .map_err(|e| e.to_string())?;
        cx.run_until_parked();
    }
    cx.advance_clock(*delay);
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    cx.capture_screenshot(window.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}

/// Fake song and preset files for the picture. The sound never reaches an audio engine.
fn picture_sound(device: Face, browse: bool, profile: &Profile) -> Result<Sound, String> {
    let mut sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    if !browse {
        return Ok(sound);
    }
    let files = InstrumentPresets::of(profile.folder());
    if device == Face::Instrument(Instrument::Drums) {
        let first = files
            .all(device)
            .into_iter()
            .next()
            .expect("Drums has factory presets");
        return first.to_sound().map_err(|error| error.to_string());
    }
    let effect = Effect::Reverb;
    let mut person = profile.me().clone();
    person.name = "Anna".into();
    let mut editor = Editor::in_memory(person);
    let track = editor
        .add_track(TrackKind::Audio, "Vocals", None)
        .map_err(|error| error.to_string())?;
    let device_in_song = Device::BuiltIn(BuiltIn {
        effect: effect.number(),
        name: effect.name().into(),
    });
    let slot = editor
        .add_slot(track, device_in_song, None, None)
        .map_err(|error| error.to_string())?;
    for (name, decay, good_for) in [
        ("Slow Lantern", 2.4, "Soft vocal tails"),
        ("Winter Hall", 4.2, "Long tails"),
        ("Close Booth", 0.4, "Spoken words"),
        ("Halo Verse", 3.2, "Sustained keys"),
        ("Tile Stairs", 1.2, "Short reflections"),
        ("Far Balcony", 5.1, "Wide spaces"),
    ] {
        editor
            .turn_knobs(slot, &[(2, Some(decay))])
            .map_err(|error| error.to_string())?;
        files
            .save(&mut editor, slot, name, "", Some(good_for), false)
            .map_err(|error| error.to_string())?;
    }
    let name = "Slow Lantern";
    files
        .star(device, name, true)
        .map_err(|error| error.to_string())?;
    let preset = files
        .named(device, name)
        .map_err(|error| error.to_string())?;
    load(&mut editor, slot, &preset).map_err(|error| error.to_string())?;
    sound = Sound::of(editor.project().slot(slot).expect("the example's slot"));
    Ok(sound)
}

pub(super) fn example(effect: Effect, cx: &mut Context<Panels>) -> Panels {
    let mut panels = Panels::default();
    let values = match effect {
        Effect::Eq => BTreeMap::from([
            (100, 1.),
            (101, 57.),
            (202, 5.),
            (302, -5.),
            (403, 2.),
            (502, 7.),
            (602, -4.),
            (702, 4.),
            (800, 1.),
        ]),
        Effect::Delay => BTreeMap::from([(3, 66.), (4, 1.), (5, 20.), (11, 65.)]),
        Effect::Reverb => BTreeMap::from([(2, 3.6), (3, 80.), (11, 80.)]),
        _ => BTreeMap::new(),
    };
    let automated = BTreeSet::from([if effect == Effect::Eq { 502 } else { 2 }]);
    panels.open(
        PanelData {
            slot: 1,
            effect: Face::Fx(effect),
            zones: vec![],
            track: "Glass Piano".into(),
            side_chain: None,
            bypassed: false,
            values,
            automated,
            sound: Sound::default(),
            fitted: Vec::new(),
            wave: WaveView::default(),
        },
        cx,
    );
    readings(&mut panels, cx);
    if effect == Effect::Eq {
        panels.set_sound(1, &example_sound(), 48000., cx);
    }
    panels
}

fn readings(panels: &mut Panels, cx: &mut App) {
    panels.set_meters(
        |_| Meters {
            input: [0.93, 0.75],
            output: [0.63, 0.58],
            reduction: 6.8,
        },
        cx,
    );
}

fn example_sound() -> Vec<f32> {
    (0..4096)
        .map(|i| {
            (1..=48)
                .map(|k| {
                    (std::f32::consts::TAU * 110. * k as f32 * i as f32 / 48000.).sin() * 0.32
                        / k as f32
                })
                .sum()
        })
        .collect()
}
