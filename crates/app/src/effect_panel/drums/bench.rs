//! `--show drums`: what the window costs while nothing plays, while a song strikes all pads and
//! while a hand pulls the Decay of the Crash. It needs `--release --features offscreen,capture`.

use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use family::live::{Ask, News};
use family::preview::data;
use moss_project_session::drums::View;
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FACE: Face = Face::Instrument(Instrument::Drums);
/// Pictures in a second.
const PACE: usize = 60;
const LONG: usize = 5 * PACE;
/// The first ones build the outlines and the shaders.
const WARM: usize = PACE;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Rests,
    Plays,
    IsPulled,
}

struct Played(View);

impl Ask for Played {
    fn drums(&self) -> Option<View> {
        Some(self.0)
    }
}

pub(crate) fn measure() -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    for (now, slots) in [
        (Now::Rests, 1),
        (Now::Plays, 1),
        (Now::IsPulled, 1),
        (Now::Rests, 10),
        (Now::Plays, 10),
        (Now::IsPulled, 10),
    ] {
        let for_window = renderer.clone();
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::bench_text_system(),
            Arc::new(()),
            move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
        );
        if let Err(error) = row(now, slots, &renderer, &mut cx) {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn row(
    now: Now,
    slots: u128,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let crash = PADS.iter().position(|pad| pad.1 == "Crash");
    let crash = crash.expect("a pad of the kit");
    let window = cx.open_window(WINDOW, |_, cx| {
        cx.new(|cx| {
            let mut panels = Panels::default();
            for slot in 0..slots {
                panels.open(data(FACE, slot, Sound::default()), cx);
                let open = Open {
                    chosen: Some(crash as u128),
                    ..Open::default()
                };
                let panel = panels.get(slot).expect("a window").panel.clone();
                panel.update(cx, |panel, cx| panel.show(open, cx));
            }
            panels
        })
    })?;
    let panels = window.entity(cx)?;
    // A window draws when one of these asks for it, and not else.
    let asks = Rc::new(Cell::new(true));
    cx.update(|cx| {
        for slot in 0..slots {
            let panel = panels.read(cx).get(slot).expect("a window").panel.clone();
            let live = panel.read(cx).family.as_ref().expect("a family").1.clone();
            let seen = asks.clone();
            cx.observe(&panel, move |_, _| seen.set(true)).detach();
            let seen = asks.clone();
            cx.observe(&live, move |_, _| seen.set(true)).detach();
        }
    });
    let decay = knobs_of_pad(crash)[Of::Decay as usize];
    let (mut view, heard, start) = (View::default(), BTreeMap::new(), Instant::now());
    let mut times = Vec::new();
    for n in 0..WARM + LONG {
        // Two beats in a second, and in each all pads.
        if now == Now::Plays && n.is_multiple_of(PACE / 2) {
            for pad in 0..PADS.len() {
                view.hits[pad] += 1;
                view.velocities[pad] = 100;
                view.levels[pad] = 0.5;
                view.ages[pad] = 0.;
            }
        }
        view.ages
            .iter_mut()
            .for_each(|age| *age += 1. / PACE as f32);
        view.levels.iter_mut().for_each(|level| *level *= 0.9);
        let begun = Instant::now();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            panels.update(cx, |panels, cx| {
                if now == Now::IsPulled {
                    let value = 100. + 50. * (n as f64 * 0.05).sin();
                    let all = (0..slots).map(|slot| {
                        let mut data = data(FACE, slot, Sound::default());
                        data.values.insert(decay, value);
                        data
                    });
                    panels.set_data(all.collect(), cx);
                }
                for slot in 0..slots {
                    let news = News {
                        now: start + Duration::from_secs(n as u64) / PACE as u32,
                        ask: &Played(view),
                        ..News::quiet(&heard)
                    };
                    panels.hear(slot, &news, cx);
                }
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
        // The outlines are made behind the window.
        let begun = Instant::now();
        cx.run_until_parked();
        let behind = begun.elapsed();
        let gpu = renderer.borrow_mut().take_gpu_stats();
        let gpu = gpu.ok().and_then(|stats| stats.frame_times.last().copied());
        if n >= WARM {
            times.push((drawn, gpu.filter(|_| drawn.is_some()), behind));
        }
    }
    let drawn = times.iter().filter(|time| time.0.is_some()).count();
    println!(
        "{slots:2} x {now:?}: {drawn} pictures in {LONG}{}{}{}",
        says("cpu", times.iter().filter_map(|time| time.0)),
        says("gpu", times.iter().filter_map(|time| time.1)),
        says("behind", times.iter().map(|time| time.2)),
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
