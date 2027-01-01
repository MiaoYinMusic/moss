//! `--show sampler`: what the window costs while nothing plays, while eight notes sound, while a
//! hand pulls the end of the loop or a slice border, and while the wave moves below the pointer.
//! It needs `--release --features offscreen,capture`.

use super::cuts::BORDER;
use super::ends::across;
use super::example::{minutes, samples, slices};
use super::heard::playing;
use super::*;
use crate::application::WINDOW;
use crate::benchmark::offscreen::{SharedRenderer, WithoutReadback};
use family::live::News;
use family::preview::data;
use gpui::{MouseMoveEvent, PlatformInput};
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FACE: Face = Face::Instrument(Instrument::Sampler);
const SLOT: u128 = 1;
/// So many pictures are measured, and so many before them build the outlines and the shaders.
const LONG: usize = 300;
const WARM: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Rests,
    Plays,
    IsPulled,
    WaveMoves,
}

struct Case {
    name: &'static str,
    fill: fn(&mut PanelData),
    /// How many times closer than the whole file one looks.
    closer: f64,
}

const CASES: [Case; 6] = [
    Case {
        name: "4 seconds",
        fill: samples,
        closer: 1.,
    },
    Case {
        name: "16 slices",
        fill: slices,
        closer: 1.,
    },
    Case {
        name: "128 zones",
        fill: many,
        closer: 1.,
    },
    Case {
        name: "10 minutes",
        fill: minutes,
        closer: 1.,
    },
    Case {
        name: "10 minutes, 15 seconds of it",
        fill: minutes,
        closer: 40.,
    },
    Case {
        name: "10 minutes, 20 milliseconds of it",
        fill: minutes,
        closer: 30_000.,
    },
];

/// The most that one Sampler can have here, all of one file.
fn many(data: &mut PanelData) {
    samples(data);
    let first = data.zones[1].clone();
    let zone = |n: u128| {
        let mut zone = first.clone();
        zone.id = ZoneId::from_raw(n + 1);
        (zone.zone.root, zone.zone.keys) = (n as u8, (n as u8, n as u8));
        zone
    };
    data.zones = (0..128).map(zone).collect();
    data.turns = Vec::new();
}

pub(crate) fn measure() -> ExitCode {
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return ExitCode::FAILURE;
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    for case in &CASES {
        for now in [Now::Rests, Now::Plays, Now::IsPulled, Now::WaveMoves] {
            let for_window = renderer.clone();
            let mut cx = gpui::HeadlessAppContext::with_platform(
                gpui_platform::bench_text_system(),
                Arc::new(()),
                move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
            );
            if let Err(error) = row(case, now, &renderer, &mut cx) {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn row(
    case: &Case,
    now: Now,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let window = cx.open_window(WINDOW, |_, cx| {
        cx.new(|cx| {
            let mut data = data(FACE, SLOT, Sound::default());
            (case.fill)(&mut data);
            let mut panels = Panels::default();
            panels.open_as(data, Some(&SAMPLER), cx);
            let panel = panels.get(SLOT).expect("a window").panel.clone();
            panel.update(cx, |panel, cx| panel.show(example::open(2), cx));
            panels
        })
    })?;
    let panels = window.entity(cx)?;
    // A window draws when one of these asks for it, and not else.
    let asks = Rc::new(Cell::new(true));
    let panel = cx.update(|cx| {
        let panel = panels.read(cx).get(SLOT).expect("a window").panel.clone();
        let live = panel.read(cx).family.as_ref().expect("a family").1.clone();
        let seen = asks.clone();
        cx.observe(&panel, move |_, _| seen.set(true)).detach();
        let seen = asks.clone();
        cx.observe(&live, move |_, _| seen.set(true)).detach();
        panel
    });
    let heard = BTreeMap::new();
    let mut begins = 0.;
    let mut pulling = None;
    let mut times = Vec::new();
    for n in 0..WARM + LONG {
        let way = (n as f64 * 0.05).sin();
        let begun = Instant::now();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            if n == 1 {
                panel.update(cx, |panel, cx| {
                    let view = sample(&panel.data, panel.open).expect("a sample").clone();
                    // The end of the loop is a good place to look at, if there is one.
                    let end = view.zone.sustain.map_or(view.zone.end / 2, |it| it.1);
                    panel.tell(cx, |own: &mut live::Sounding| {
                        own.zoom.look_at(&view, end as f64, case.closer);
                        begins = own.zoom.of(&view).first;
                    });
                    panel.follow_notes(cx);
                });
            }
            if n == 2 && now == Now::IsPulled {
                let (at, travel) = grip_to_pull(&panels, w, cx);
                pulling = Some((at, travel));
                let press = MouseDownEvent {
                    position: at,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..MouseDownEvent::default()
                };
                w.dispatch_event(PlatformInput::MouseDown(press), cx);
            } else if let Some((at, travel)) = pulling {
                let pull = MouseMoveEvent {
                    position: at + point(px(travel * way as f32), px(0.)),
                    pressed_button: Some(MouseButton::Left),
                    ..MouseMoveEvent::default()
                };
                w.dispatch_event(PlatformInput::MouseMove(pull), cx);
            }
            if n > 2 && now == Now::WaveMoves {
                panel.update(cx, |panel, cx| {
                    let view = sample(&panel.data, panel.open).expect("a sample").clone();
                    panel.tell(cx, |own: &mut live::Sounding| {
                        let mut part = own.zoom.of(&view);
                        part.pan(begins + part.span * 0.2 * way);
                        own.zoom.set(&view, part);
                    });
                });
            }
            let frame = (begins as usize + 40 * n) as u32;
            let notes = [0, 300, 700, 900, 1_500, 2_000, 4_000, 9_000];
            let notes = notes.map(|late| (2, frame + late, 0.7));
            let notes = if now == Now::Plays { &notes[..] } else { &[] };
            let news = News {
                ask: &playing(notes),
                ..News::quiet(&heard)
            };
            panels.update(cx, |panels, cx| panels.hear(SLOT, &news, cx));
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
        "{}, {now:?}: {drawn} pictures in {LONG}{}{}",
        case.name,
        says("cpu", times.iter().filter_map(|time| time.0)),
        says("gpu", times.iter().filter_map(|time| time.1)),
    );
    Ok(())
}

fn grip_to_pull(panels: &Entity<Panels>, w: &Window, cx: &App) -> (Pos, f32) {
    let floating = panels.read(cx).get(SLOT).expect("the window");
    let panel = floating.panel.read(cx);
    let (id, travel) = match panel.value(MODE, cx) == SLICE {
        // The second slice is open. Its border stays between its neighbours.
        true => (BORDER, 14.),
        false => (controls::LOOP_END, 90.),
    };
    let view = sample(&panel.data, panel.open).expect("a sample");
    let part = panel.own::<live::Sounding>(cx).zoom.of(view);
    let x = part.along(panel.numbers(cx).value(id) * moss_project_session::SAMPLE_RATE);
    let rows = wave::Rows::of(panel.layout(w).expect("the layout"));
    let origin = floating.origin.expect("the window has been placed");
    (origin + point(across(x), px(rows.top - 7.)), travel)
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
