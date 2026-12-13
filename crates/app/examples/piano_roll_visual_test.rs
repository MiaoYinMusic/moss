//! A standalone visual test so Metal and AppKit run on the main thread.
//! Run with --features capture --example piano_roll_visual_test -- --mute output.png.
//! Add the offscreen feature and --scroll to time 120 frames with 20,000 notes.
//! No application window, plugin discovery or audio engine.
#![allow(dead_code)] // Only the widgets used by the roll are exercised here.

#[cfg(feature = "capture")]
#[path = "../src/commands.rs"]
mod commands;
#[cfg(feature = "capture")]
#[path = "../src/grid.rs"]
mod grid;
#[cfg(feature = "capture")]
#[path = "../src/musical_time.rs"]
mod musical_time;
#[cfg(feature = "capture")]
#[path = "../src/piano_roll.rs"]
mod piano_roll;
#[cfg(feature = "capture")]
#[path = "../src/theme.rs"]
mod theme;
#[cfg(feature = "capture")]
#[path = "../src/ui.rs"]
mod ui;
#[cfg(feature = "capture")]
#[path = "../src/viewport.rs"]
mod viewport;

#[cfg(not(feature = "capture"))]
fn main() {
    eprintln!("Run the visual test with --features capture and pass --mute output.png");
}

#[cfg(feature = "capture")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gpui::{Focusable, HeadlessAppContext, prelude::*, px, size};
    use moss_model::{Bars, TICKS_PER_WHOLE as BAR};
    use piano_roll::{PianoRoll, RollContent, RollNote};
    use std::sync::Arc;

    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() < 2 || args[0] != "--mute" {
        return Err("Pass --mute output.png [--locked] [--scroll]".into());
    }
    let scroll = args.iter().any(|arg| arg == "--scroll");
    if scroll && !cfg!(feature = "offscreen") {
        return Err("Enable the offscreen feature to time scrolling".into());
    }
    let timing = std::rc::Rc::new(std::cell::Cell::new(false));
    #[cfg(feature = "offscreen")]
    let renderer = {
        let timing = timing.clone();
        move || {
            Ok(gpui_platform::current_headless_renderer()?.map(|inner| {
                Box::new(Timed(inner, timing.clone())) as Box<dyn gpui::PlatformHeadlessRenderer>
            }))
        }
    };
    #[cfg(not(feature = "offscreen"))]
    let renderer = gpui_platform::current_headless_renderer;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        renderer,
    );
    let mut notes = Vec::new();
    for (bar, keys) in [
        [60, 64, 67, 69, 67, 64],
        [59, 62, 67, 66, 64, 62],
        [60, 64, 69, 67, 64, 60],
        [59, 62, 65, 67, 62, 64],
    ]
    .iter()
    .enumerate()
    {
        for (i, &key) in keys.iter().enumerate() {
            notes.push(RollNote {
                id: notes.len() as u128,
                key,
                start: bar as i64 * BAR + [0, 0, 480, 960, 1920, 2880][i],
                length: [1720, 740, 440, 920, 860, 540][i],
                velocity: [12, 65, 81, 105, 127, 38][(bar + i) % 6],
            });
        }
    }
    if scroll {
        let phrase = notes;
        notes = (0..20_000)
            .map(|i| {
                let mut n = phrase[i % phrase.len()];
                n.id = i as u128;
                n.start += (i / phrase.len()) as i64 * 4 * BAR;
                n
            })
            .collect();
    }
    let content = RollContent {
        name: "Electric Piano".into(),
        color: theme::track(1).wave,
        region: (4 * BAR, if scroll { 3200 * BAR } else { 8 * BAR }),
        offset: 4 * BAR,
        notes: notes.into(),
        bars: Bars::default(),
        locked_by: args.iter().any(|a| a == "--locked").then(|| "Alex".into()),
    };
    let handle = cx.open_window(size(px(1152.0), px(312.0)), |window, cx| {
        cx.new(|cx| {
            let mut roll = PianoRoll::new(cx);
            roll.set_content(Some(content), cx);
            roll.set_playhead((5 * BAR + 1120) as f64, true);
            roll.select([8, 9], cx);
            roll.focus_handle(cx).focus(window, cx);
            roll
        })
    })?;
    cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
    let picture = cx.capture_screenshot(handle.into())?;
    picture.save(&args[1])?;
    if scroll {
        use gpui::{PlatformInput, ScrollDelta, ScrollEvent, point};
        use std::time::Instant;
        timing.set(true);
        let mut times = Vec::new();
        for _ in 0..120 {
            let start = Instant::now();
            cx.update_window(handle.into(), |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(520.0), px(145.0)),
                        delta: ScrollDelta::Pixels(point(px(-18.0), px(0.0))),
                        ..Default::default()
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
            })?;
            let layout = start.elapsed();
            cx.capture_screenshot(handle.into())?;
            times.push((layout, start.elapsed()));
        }
        timing.set(false);
        if cx.capture_screenshot(handle.into())? == picture {
            return Err("Scrolling did not move the notes".into());
        }
        times.sort_unstable();
        let layout = times[114].0;
        times.sort_unstable_by_key(|t| t.1);
        println!(
            "20,000 notes, 120 scroll frames, p95 {layout:?} to draw, {:?} through GPU completion",
            times[114].1
        );
    }
    Ok(())
}

// Pixel readback alone can take longer than a frame. As in offscreen.rs,
// submit the scene directly and wait for Metal before timing the next one.
#[cfg(all(feature = "capture", feature = "offscreen"))]
struct Timed(
    Box<dyn gpui::PlatformHeadlessRenderer>,
    std::rc::Rc<std::cell::Cell<bool>>,
);

#[cfg(all(feature = "capture", feature = "offscreen"))]
impl gpui::PlatformHeadlessRenderer for Timed {
    fn render_scene_to_image(
        &mut self,
        scene: &gpui::Scene,
        size: gpui::Size<gpui::DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        if !self.1.get() {
            return self.0.render_scene_to_image(scene, size);
        }
        self.render_scene(scene, size)?;
        self.0.take_gpu_stats()?;
        Ok(image::RgbaImage::new(0, 0))
    }

    fn render_scene(
        &mut self,
        scene: &gpui::Scene,
        size: gpui::Size<gpui::DevicePixels>,
    ) -> anyhow::Result<()> {
        self.0.render_scene(scene, size)
    }

    fn sprite_atlas(&self) -> std::sync::Arc<dyn gpui::PlatformAtlas> {
        self.0.sprite_atlas()
    }
}
