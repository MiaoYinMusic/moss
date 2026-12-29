//! `--show wave-synth`: how long a picture of the window takes while a note sounds. It needs
//! `--release --features offscreen,capture`.

use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use moss_project_session::wave_synth::{Passing, Stage};
use std::{cell::RefCell, process::ExitCode, rc::Rc, sync::Arc, time::Instant};

pub(crate) fn measure() -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    let for_window = renderer.clone();
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::bench_text_system(),
        Arc::new(()),
        move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
    );
    for (page, slots) in [
        (Page::Sound, 0),
        (Page::Sound, 1),
        (Page::Osc(0), 1),
        (Page::Filter, 1),
        (Page::Source(3), 1),
        (Page::Sound, 10),
    ] {
        let window = cx.open_window(WINDOW, |_, cx| cx.new(|cx| panels(page, slots, cx)));
        let window = window.expect("a window without a screen opens");
        let mut times = Vec::new();
        for n in 0..300 {
            let view = sounding(0.5 + 0.4 * (n as f32 * 0.05).sin());
            let start = Instant::now();
            let drawn = cx.update_window(window.into(), |layer, w, cx| {
                if let Ok(layer) = layer.downcast::<Panels>() {
                    layer.update(cx, |layer, cx| {
                        layer.set_waves(|_| Some(view), cx);
                    });
                }
                w.draw(cx).clear(cx);
                w.render_to_image()
            });
            if let Err(error) = drawn.and_then(|image| image) {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
            let cpu = start.elapsed();
            let gpu = renderer.borrow_mut().take_gpu_stats();
            let gpu = gpu.ok().and_then(|stats| stats.frame_times.last().copied());
            times.push([cpu, gpu.unwrap_or_default()].map(|time| time.as_secs_f64() * 1e3));
        }
        let mut row = format!("{slots:2} x {page:?}, first {:.1} ms", times[0][0]);
        for (k, name) in ["cpu", "gpu"].into_iter().enumerate() {
            // The first ones build the tables and the shaders.
            let mut times: Vec<_> = times[60..].iter().map(|time| time[k]).collect();
            times.sort_by(f64::total_cmp);
            let [middle, late] = [50, 95].map(|percent| times[times.len() * percent / 100]);
            let best = times[0];
            row += &format!(", {name} ms best {best:.2} p50 {middle:.2} p95 {late:.2}");
        }
        println!("{row}");
    }
    ExitCode::SUCCESS
}

fn panels(page: Page, slots: u128, cx: &mut Context<Panels>) -> Panels {
    let mut layer = Panels::default();
    for slot in 0..slots {
        let data = PanelData {
            slot,
            effect: Face::Instrument(Instrument::WaveSynth),
            zones: vec![],
            track: "Lead".into(),
            side_chain: None,
            bypassed: false,
            values: [(4130, 1.), (4160, 1.), (4200, 1.)].into(),
            automated: BTreeSet::new(),
            wave: WaveView::default(),
        };
        layer.open(data, cx);
        if let Some(open) = layer.get(slot) {
            let go = |p: &mut Panel, cx: &mut Context<Panel>| p.go(p.wave.at(page), cx);
            open.panel.update(cx, go);
        }
    }
    layer
}

/// A note that moves half of the knobs.
fn sounding(place: f32) -> View {
    let passing = Passing {
        stage: Stage::Decay,
        way: place,
        level: place,
    };
    View {
        moved: std::array::from_fn(|n| if n % 2 == 0 { place } else { 0.5 }),
        envelopes: [passing; 3],
        lfos: [place; 4],
        random: [place; 4],
        up: 0.,
        voices: 1,
        keys: 1 << 60,
    }
}
