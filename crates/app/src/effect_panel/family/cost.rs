//! What the window of one of Moss's own devices costs: how many pictures it asks for while it
//! rests, while a song plays and while a hand pulls one of its numbers, and how long they take. It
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
    /// The number that the hand pulls, where it begins, and how far it goes to both sides.
    pub pulled: (u16, f64, f64),
    pub heard: fn(&Sound) -> Box<dyn Heard>,
}

/// What the windows hear while they are measured.
pub(in crate::effect_panel) trait Heard {
    /// The song goes on by one picture.
    fn play(&mut self);
    /// This number is in a hand.
    fn pull(&mut self, _id: u16, _value: f64) {}
    fn tell(&self, hear: &mut dyn FnMut(&News));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Rests,
    Plays,
    IsPulled,
}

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
        _ => return None,
    };
    let renderer = gpui_platform::current_headless_renderer();
    let Ok(Some(renderer)) = renderer else {
        eprintln!("This computer cannot draw without a window.");
        return Some(ExitCode::FAILURE);
    };
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    for slots in [1, 10] {
        for now in [Now::Rests, Now::Plays, Now::IsPulled] {
            let for_window = renderer.clone();
            let mut cx = gpui::HeadlessAppContext::with_platform(
                gpui_platform::bench_text_system(),
                Arc::new(()),
                move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
            );
            if let Err(error) = row(&case, now, slots, &renderer, &mut cx) {
                eprintln!("{error}");
                return Some(ExitCode::FAILURE);
            }
        }
    }
    Some(ExitCode::SUCCESS)
}

fn row(
    case: &Case,
    now: Now,
    slots: u128,
    renderer: &SharedRenderer,
    cx: &mut gpui::HeadlessAppContext,
) -> anyhow::Result<()> {
    let data = |slot| preview::data(case.face, slot, case.sound.clone());
    let family = match case.face {
        Face::Midi(MidiEffect::NoteRepeater) => Some(&note_repeater::REPEATER),
        Face::Midi(MidiEffect::Randomizer) => Some(&randomizer::RANDOMIZER),
        face => Family::of(face),
    };
    let window = cx.open_window(WINDOW, |_, cx| {
        cx.new(|cx| {
            let mut panels = Panels::default();
            for slot in 0..slots {
                panels.open_as(data(slot), family, cx);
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
    let (mut heard, start) = ((case.heard)(&case.sound), Instant::now());
    let (id, middle, far) = case.pulled;
    let mut times = Vec::new();
    for n in 0..WARM + LONG {
        let value = middle + far * (n as f64 * 0.05).sin();
        match now {
            Now::Rests => {}
            Now::Plays => heard.play(),
            Now::IsPulled => heard.pull(id, value),
        }
        let begun = Instant::now();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            panels.update(cx, |panels, cx| {
                if now == Now::IsPulled {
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
