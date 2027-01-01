//! `--show wave-synth`: what the window costs at rest, with a knob in a hand and while a note
//! sounds. It needs `--release --features offscreen,capture`.

use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use crate::offline_session::TempProfile;
use family::cost::says;
use moss_project_session::Profile;
use moss_project_session::wave_synth::{Modulation, Passing, Stage};
use std::{
    cell::{Cell, RefCell},
    process::ExitCode,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const PICTURES: usize = 300;
/// The first ones build the tables and the shaders.
const WARM: usize = 60;

pub(crate) fn measure() -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    let temp = TempProfile::new();
    let profile = match temp
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|temp| Profile::open(temp.folder()).map_err(|error| error.to_string()))
    {
        Ok((profile, _)) => Some(profile),
        Err(error) => {
            eprintln!("Without presets: {error}");
            None
        }
    };
    let mut cx = headless(&renderer, profile.as_ref());
    for (page, slots, pairs) in [
        (Page::Sound, 0, 0),
        (Page::Sound, 1, 0),
        (Page::Sound, 1, 40),
        (Page::Osc(0), 1, 40),
        (Page::Filter, 1, 40),
        (Page::Source(3), 1, 40),
        (Page::Effects, 1, 40),
        (Page::Matrix, 1, 40),
        (Page::Presets, 1, 40),
        (Page::Sound, 10, 0),
        (Page::Sound, 10, 40),
    ] {
        let window = cx.open_window(WINDOW, |_, cx| cx.new(|cx| panels(page, slots, pairs, cx)));
        let window = window.expect("a window without a screen opens");
        cx.run_until_parked();
        let mut times = Vec::new();
        for n in 0..PICTURES {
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
            let gpu = gpu_time(&renderer);
            times.push([cpu, gpu.unwrap_or_default()].map(|time| time.as_secs_f64() * 1e3));
        }
        let mut row = format!(
            "{slots:2} x {page:?} with {pairs} modulations, first {:.1} ms",
            times[0][0]
        );
        for (k, name) in ["cpu", "gpu"].into_iter().enumerate() {
            let mut times: Vec<_> = times[WARM..].iter().map(|time| time[k]).collect();
            times.sort_by(f64::total_cmp);
            let [middle, late] = [50, 95].map(|percent| times[times.len() * percent / 100]);
            let best = times[0];
            row += &format!(", {name} ms best {best:.2} p50 {middle:.2} p95 {late:.2}");
        }
        println!("{row}");
    }
    drop(cx);
    for (page, knob) in [
        (Page::Sound, 4010),
        (Page::Osc(0), 4102),
        (Page::Filter, 4202),
        (Page::Effects, 6003),
    ] {
        let mut cx = headless(&renderer, profile.as_ref());
        if let Err(error) = rest_and_pull(page, knob, &renderer, &mut cx) {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn headless(renderer: &SharedRenderer, profile: Option<&Profile>) -> gpui::HeadlessAppContext {
    let renderer = renderer.clone();
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::bench_text_system(),
        Arc::new(()),
        move || Ok(Some(Box::new(WithoutReadback(renderer.clone())))),
    );
    if let Some(profile) = profile {
        cx.update(|cx| library::install(profile, cx));
    }
    cx
}

fn gpu_time(renderer: &SharedRenderer) -> Option<Duration> {
    let stats = renderer.borrow_mut().take_gpu_stats().ok()?;
    stats.frame_times.last().copied()
}

fn rest_and_pull(
    page: Page,
    knob: u16,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let window = cx.open_window(WINDOW, |_, cx| cx.new(|cx| panels(page, 1, 40, cx)))?;
    let layer = window.entity(cx)?;
    let initial = data(0, 40);
    let asks = Rc::new(Cell::new(true));
    cx.update(|cx| {
        let panel = layer.read(cx).get(0).expect("a window").panel.clone();
        let wave = panel.read(cx);
        let live = wave.live.clone().expect("a Wave Synth");
        let rings = wave.rings.clone().expect("a Wave Synth");
        // Any of the three can ask for a new picture on this tick.
        let seen = asks.clone();
        cx.observe(&panel, move |_, _| seen.set(true)).detach();
        let seen = asks.clone();
        cx.observe(&live, move |_, _| seen.set(true)).detach();
        let seen = asks.clone();
        cx.observe(&rings, move |_, _| seen.set(true)).detach();
    });
    for (name, pulling) in [("at rest", false), ("in a pull", true)] {
        let mut cpu = Vec::new();
        let mut gpu = Vec::new();
        for n in 0..WARM + PICTURES {
            let begun = Instant::now();
            cx.update_window(window.into(), |_, w, cx| {
                w.simulate_next_frame(cx);
                layer.update(cx, |layer, cx| {
                    layer.set_waves(|_| None, cx);
                    if pulling {
                        let unit = 0.5 + 0.4 * (n as f64 * 0.05).sin();
                        let mut data = initial.clone();
                        data.values.insert(knob, parameter(knob).from_unit(unit));
                        layer.set_data(vec![data], cx);
                    }
                });
            })?;
            if asks.take() {
                cx.update_window(window.into(), |_, w, cx| {
                    w.draw(cx).clear(cx);
                    w.render_to_image()
                })??;
                let elapsed = begun.elapsed();
                let frame = gpu_time(renderer);
                if n >= WARM {
                    cpu.push(elapsed);
                    gpu.extend(frame);
                }
            }
            cx.run_until_parked();
        }
        println!(
            " 1 x {page:?} with 40 modulations {name}: {} pictures in {PICTURES}{}{}",
            cpu.len(),
            says("cpu", cpu.into_iter()),
            says("gpu", gpu.into_iter()),
        );
    }
    Ok(())
}

fn panels(page: Page, slots: u128, pairs: usize, cx: &mut Context<Panels>) -> Panels {
    let mut layer = Panels::default();
    for slot in 0..slots {
        layer.open(data(slot, pairs), cx);
        if let Some(open) = layer.get(slot) {
            let go = |p: &mut Panel, cx: &mut Context<Panel>| p.go(p.wave.at(page), cx);
            open.panel.update(cx, go);
        }
    }
    layer
}

fn data(slot: u128, pairs: usize) -> PanelData {
    PanelData {
        slot,
        effect: Face::Instrument(Instrument::WaveSynth),
        zones: vec![],
        turns: vec![],
        track: "Lead".into(),
        side_chain: None,
        bypassed: false,
        values: [(4130, 1.), (4160, 1.), (4200, 1.)].into(),
        automated: BTreeSet::new(),
        sound: Sound::default(),
        is_tried: false,
        fitted: Vec::new(),
        wave: WaveView {
            modulations: modulations(pairs),
        },
    }
}

/// Each source moves some knobs, and the first eight knobs two or three of them.
fn modulations(count: usize) -> Vec<Modulation> {
    let one = |n: usize| Modulation {
        source: n % 11,
        target: if n < 20 { n % 8 } else { n },
        amount: 20. + n as f64,
        both: n.is_multiple_of(2),
        via: (n.is_multiple_of(5)).then_some(13),
    };
    (0..count).map(one).collect()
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
