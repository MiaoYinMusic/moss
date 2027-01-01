//! What the window of one of Moss's own devices costs: how many pictures it asks for while it
//! rests, while a song plays and while a hand pulls a control, and how long they take. It
//! needs `--release --features offscreen,capture`.

use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use live::News;
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Pictures in a second.
pub(in crate::effect_panel) const PACE: usize = 60;
const LONG: usize = 5 * PACE;
/// The first ones build the outlines and the shaders, and the echoes of a Delay have to come.
const WARM: usize = 2 * PACE;

pub(in crate::effect_panel) struct Case {
    pub face: Face,
    pub open: Open,
    pub sound: Sound,
    pub setup: Setup,
}

pub(in crate::effect_panel) enum Setup {
    /// The number that the hand pulls, where it begins, and how far it goes to both sides.
    Number((u16, f64, f64), fn(&Sound) -> Box<dyn Heard>),
    Window {
        family: &'static Family,
        fill: fn(&mut PanelData),
        heard: Box<dyn Fn() -> Box<dyn Heard>>,
    },
}

/// What the windows hear while they are measured.
pub(in crate::effect_panel) trait Heard {
    /// The song goes on by one picture.
    fn play(&mut self);
    /// This number is in a hand.
    fn pull(&mut self, _id: u16, _value: f64) {}
    fn in_window(
        &mut self,
        _n: usize,
        _way: f64,
        _is_pulled: bool,
        _panels: &Entity<Panels>,
        _w: &mut Window,
        _cx: &mut App,
    ) {
    }
    fn tell(&self, hear: &mut dyn FnMut(&News));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Rests,
    Plays,
    IsPulled,
}

const ROWS: [Now; 3] = [Now::Rests, Now::Plays, Now::IsPulled];

/// `None` if nobody measures a window of this name.
pub(crate) fn measure(show: &str) -> Option<ExitCode> {
    let case = match show {
        "arpeggiator" => midi::cost::arpeggiator(),
        "chord" => midi::cost::chord(),
        "transposer" => midi::cost::transposer(),
        "velocity" => midi::cost::velocity(),
        "note-repeater" => midi::cost::note_repeater(),
        "randomizer" => midi::cost::randomizer(),
        "compressor" => dynamics::cost::compressor(),
        "delay" => delay::cost::delay("Lead Dotted"),
        "delay-dense" => delay::cost::delay(delay::DENSE_PRESET),
        "drums" => drums::cost::drums(),
        "eq" => eq::cost::measure::case(),
        "gain" => dynamics::cost::gain(),
        "gate" => dynamics::cost::gate(),
        "limiter" => dynamics::cost::limiter(),
        "sampler-moves" => {
            let cases = sampler::cost::moving().map(|(name, case)| (Some(name), case));
            return Some(run(cases, &[1], &[Now::IsPulled]));
        }
        "sampler-mapping" | "sampler-modulation" => {
            let case = sampler::cost::page(show);
            return Some(run([(None, case)], &[1, 10], &[Now::Rests, Now::Plays]));
        }
        _ => return Some(run([(None, sampler::cost::case(show)?)], &[1], &ROWS)),
    };
    Some(run([(None, case)], &[1, 10], &ROWS))
}

fn run(
    cases: impl IntoIterator<Item = (Option<&'static str>, Case)>,
    counts: &[u128],
    rows: &[Now],
) -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    for (name, case) in cases {
        if let Some(name) = name {
            println!("{name}");
        }
        for &slots in counts {
            for &now in rows {
                let for_window = renderer.clone();
                let mut cx = gpui::HeadlessAppContext::with_platform(
                    gpui_platform::bench_text_system(),
                    Arc::new(()),
                    move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
                );
                if let Err(error) = row(&case, now, slots, &renderer, &mut cx) {
                    eprintln!("{error}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn row(
    case: &Case,
    now: Now,
    slots: u128,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let data = |slot| preview::data(case.face, slot, case.sound.clone());
    let window = cx.open_window(WINDOW, |_, cx| {
        cx.new(|cx| {
            let mut panels = Panels::default();
            for slot in 0..slots {
                let mut data = data(slot);
                match &case.setup {
                    Setup::Number(..) => panels.open(data, cx),
                    Setup::Window { family, fill, .. } => {
                        fill(&mut data);
                        panels.open_as(data, Some(*family), cx);
                    }
                }
                let panel = panels.get(slot).expect("a window").panel.clone();
                panel.update(cx, |panel, cx| panel.show(case.open, cx));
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
    let (mut heard, number, warm) = match &case.setup {
        Setup::Number(pulled, heard) => (heard(&case.sound), Some(*pulled), WARM),
        Setup::Window { heard, .. } => (heard(), None, PACE),
    };
    let start = Instant::now();
    let mut times = Vec::new();
    for n in 0..warm + LONG {
        let way = (n as f64 * 0.05).sin();
        let is_pulled = now == Now::IsPulled;
        let pulled = number
            .filter(|_| is_pulled)
            .map(|(id, middle, far)| (id, middle + far * way));
        if now == Now::Plays {
            heard.play();
        }
        if let Some((id, value)) = pulled {
            heard.pull(id, value);
        }
        let begun = Instant::now();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            if number.is_none() {
                heard.in_window(n, way, is_pulled, &panels, w, cx);
            }
            panels.update(cx, |panels, cx| {
                if let Some((id, value)) = pulled {
                    let all = (0..slots).map(|slot| {
                        let mut data = data(slot);
                        data.values.insert(id, value);
                        data
                    });
                    panels.set_data(all.collect(), cx);
                }
                heard.tell(&mut |news| {
                    let now = start + Duration::from_secs(n as u64) / PACE as u32;
                    for slot in 0..slots {
                        panels.hear(slot, &News { now, ..*news }, cx);
                    }
                });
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
        if n >= warm {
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

pub(in crate::effect_panel) fn says(name: &str, times: impl Iterator<Item = Duration>) -> String {
    let mut times: Vec<_> = times.map(|time| time.as_secs_f64() * 1e3).collect();
    if times.is_empty() {
        return String::new();
    }
    times.sort_by(f64::total_cmp);
    let [middle, late] = [50, 95].map(|percent| times[times.len() * percent / 100]);
    format!(", {name} ms p50 {middle:.2} p95 {late:.2}")
}
