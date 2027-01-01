//! `--show delay`: what the window costs at rest, while drums go through a Delay and while a hand
//! pulls Feedback, with a usual preset and with the one that has the most walls. It needs
//! `--release --features offscreen,capture`.

use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use crate::effect_panel::dynamics::bench::{self, Bench, drums};
use family::preview::data;
use std::cell::Cell;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FACE: Face = Face::Fx(Effect::Delay);
/// Pictures in a second.
const PACE: usize = 60;
const LONG: usize = 5 * PACE;
/// The first ones build the shaders, and the echoes have to come.
const WARM: usize = 2 * PACE;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Rests,
    Plays,
    IsPulled,
}

pub(crate) fn measure() -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    for preset in ["Lead Dotted", "Guitar Ambient"] {
        for now in [Now::Rests, Now::Plays, Now::IsPulled] {
            let for_window = renderer.clone();
            let mut cx = gpui::HeadlessAppContext::with_platform(
                gpui_platform::bench_text_system(),
                Arc::new(()),
                move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
            );
            if let Err(error) = row(preset, now, &renderer, &mut cx) {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn row(
    preset: &str,
    now: Now,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let presets = FACE.presets().iter();
    let preset = presets.into_iter().find(|it| it.name == preset);
    let preset = preset.expect("one of ours");
    let mut values: BTreeMap<_, _> = Effect::Delay
        .parameters()
        .iter()
        .map(|p| (p.id, p.default))
        .collect();
    values.extend(preset.to_sound()?.knobs);
    let data = |values: &BTreeMap<u16, f64>| PanelData {
        values: values.clone(),
        ..data(FACE, 1, Sound::default())
    };
    let window = cx.open_window(WINDOW, |_, cx| {
        cx.new(|cx| {
            let mut panels = Panels::default();
            panels.open(data(&values), cx);
            panels
        })
    })?;
    let panels = window.entity(cx)?;
    // A window draws when one of these asks for it, and not else.
    let asks = Rc::new(Cell::new(true));
    cx.update(|cx| {
        let panel = panels.read(cx).get(1).expect("a window").panel.clone();
        let live = panel.read(cx).family.as_ref().expect("a family").1.clone();
        let seen = asks.clone();
        cx.observe(&panel, move |_, _| seen.set(true)).detach();
        let seen = asks.clone();
        cx.observe(&live, move |_, _| seen.set(true)).detach();
    });
    let mut device = Bench::new(Effect::Delay, &values);
    let feedback = values[&FEEDBACK];
    let mut times = Vec::new();
    for n in 0..WARM + LONG {
        let sound = move |frame| match now {
            Now::Rests => [0.; 2],
            _ => drums(frame),
        };
        device.play(bench::RATE as usize / PACE, &sound, None);
        let begun = Instant::now();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            panels.update(cx, |panels, cx| {
                if now == Now::IsPulled {
                    values.insert(FEEDBACK, feedback + 5. * (n as f64 * 0.05).sin());
                    panels.set_data(vec![data(&values)], cx);
                }
                device.tell(|news| panels.hear(1, news, cx));
            });
        })?;
        let mut drawn = None;
        if asks.take() {
            cx.update_window(window.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                w.render_to_image()
            })??;
            drawn = Some(begun.elapsed());
        }
        cx.run_until_parked();
        let gpu = renderer.borrow_mut().take_gpu_stats();
        let gpu = gpu.ok().and_then(|stats| stats.frame_times.last().copied());
        if n >= WARM {
            times.push((drawn, gpu.filter(|_| drawn.is_some())));
        }
    }
    let drawn = times.iter().filter(|time| time.0.is_some()).count();
    println!(
        "{} {now:?}: {drawn} pictures in {LONG}{}{}",
        preset.name,
        says("cpu", times.iter().filter_map(|time| time.0)),
        says("gpu", times.iter().filter_map(|time| time.1)),
    );
    Ok(())
}

fn says(name: &str, times: impl Iterator<Item = Duration>) -> String {
    let mut times: Vec<_> = times.map(|time| time.as_secs_f64() * 1e3).collect();
    if times.is_empty() {
        return String::new();
    }
    times.sort_by(f64::total_cmp);
    let [middle, late] = [50, 95].map(|percent| times[times.len() * percent / 100]);
    format!(", {name} ms p50 {middle:.2} p95 {late:.2}")
}
