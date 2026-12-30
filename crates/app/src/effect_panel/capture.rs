//! Save pictures of example panels of Moss's own effects.

use super::*;
use gpui::HeadlessAppContext;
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
    if effect.is_none() && show != "effect-family" {
        return Err("Choose effect-family, effect-eq, effect-compressor, effect-reverb, effect-delay, effect-limiter or effect-gain.".into());
    }
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let extent = effect.map_or_else(
        || Layout::EFFECT.extent(),
        |effect| dimensions(Face::Fx(effect)),
    );
    let overhead = if show == "effect-family" {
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
                        let mut panels = Panels::default();
                        family::open_example(&mut panels, 1, cx);
                        readings(&mut panels, cx);
                        panels
                    }
                })
            },
        )
        .map_err(|e| e.to_string())?;
    cx.advance_clock(*delay);
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    cx.capture_screenshot(window.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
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
