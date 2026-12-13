//! `--bench-offscreen`: the same benchmark without a window on the screen.
//!
//! GPUI stops drawing while its window is hidden or the screen is locked. Here
//! the real interface is drawn into a texture instead, at the pace of a 120 Hz
//! display. That covers layout, painting, text and the GPU, but not what comes
//! after: handing the frame to the window server and waiting for the display.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    DevicePixels, GpuStats, HeadlessAppContext, PlatformAtlas, PlatformHeadlessRenderer, Scene,
    Size, prelude::*, px, size,
};

use crate::bench::Bench;
use crate::document::Document;
use crate::frame_stats::percentiles;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::shell::Shell;
use crate::timeline::Timeline;

const REFRESH: Duration = Duration::from_nanos(1_000_000_000 / 120);

/// Sleeping may end late by this much, so the last part of a wait is spent
/// spinning.
const SLEEP_ERROR: Duration = Duration::from_millis(2);

type SharedRenderer = Rc<RefCell<Box<dyn PlatformHeadlessRenderer>>>;

/// GPUI only offers to render into an image, and copying that image back costs
/// more than drawing it. This renders without the copy.
struct WithoutReadback(SharedRenderer);

impl PlatformHeadlessRenderer for WithoutReadback {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render_scene(scene, size)?;
        Ok(image::RgbaImage::new(0, 0))
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.0.borrow_mut().render_scene(scene, size)
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.borrow().sprite_atlas()
    }

    fn take_gpu_stats(&mut self) -> anyhow::Result<GpuStats> {
        self.0.borrow_mut().take_gpu_stats()
    }
}

pub fn run(document: Document) -> anyhow::Result<()> {
    let renderer = gpui_platform::current_headless_renderer()?
        .ok_or_else(|| anyhow::anyhow!("no offscreen renderer on this platform"))?;
    let renderer: SharedRenderer = Rc::new(RefCell::new(renderer));
    let for_window = renderer.clone();
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::bench_text_system(),
        Arc::new(()),
        move || Ok(Some(Box::new(WithoutReadback(for_window.clone())))),
    );

    let mut timeline = None;
    let window = cx.open_window(size(px(1440.0), px(800.0)), |window, cx| {
        let document = cx.new(|_| document);
        let rack = Rack::new(None);
        let bench = Some(Bench::new(Some(REFRESH)));
        let the_timeline = cx.new(|cx| Timeline::new(document.clone(), rack.clone(), bench, cx));
        timeline = Some(the_timeline.clone());
        let plugins = cx.new(|cx| {
            let paths = loindaw_host::find_bundles(loindaw_host::default_plugin_dir());
            PluginPanel::new(rack.clone(), paths, cx)
        });
        cx.new(|cx| Shell::new(document, rack, the_timeline, plugins, true, window, cx))
    })?;
    let timeline = timeline.expect("the window was built");

    let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
    let mut refresh = Instant::now();
    let report = loop {
        let started = Instant::now();
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            window.render_to_image()
        })??;
        cpu.push(started.elapsed());
        // Waits for the GPU, so one frame never overlaps the next.
        gpu.extend(renderer.borrow_mut().take_gpu_stats()?.frame_times);

        let finished = cx.update(|cx| {
            let bench = timeline.read(cx).bench.as_ref()?;
            bench.is_finished().then(|| bench.report())
        });
        if let Some(report) = finished {
            break report;
        }
        // A frame that took too long misses its refresh, as on a real display.
        while refresh <= Instant::now() {
            refresh += REFRESH;
        }
        std::thread::sleep((refresh - SLEEP_ERROR).saturating_duration_since(Instant::now()));
        while Instant::now() < refresh {
            std::hint::spin_loop();
        }
    };
    print!("{report}");
    for (name, times) in [("cpu, whole frame", cpu), ("gpu", gpu)] {
        if let Some(p) = percentiles(times.into_iter()) {
            println!(
                "{name:17} ms: p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2}",
                p.p50, p.p95, p.p99, p.max
            );
        }
    }
    Ok(())
}
