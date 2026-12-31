//! Settings > General > Interface Size. The whole interface grows, in all windows at once.
//!
//! Whoever draws knows nothing about it, because the window system converts, see [`platform`]. A
//! hidden Moss and most tests have the window system of GPUI for tests, which cannot be wrapped.
//! There, only the windows get smaller inside, and the driver sets the scale.

#[cfg(not(windows))]
mod platform;
#[cfg(test)]
mod tests;

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Application, AsyncWindowContext, Bounds, Entity, Pixels, Point, Size,
    Window, WindowBounds, point, px,
};
pub use moss_ui_kit::interface_size::{InterfaceSize, of};

use crate::application::{MIN_START_WINDOW, MIN_WINDOW};
use crate::project_window::ProjectWindow;
use crate::settings::Settings;
use crate::start_window::StartWindow;
use crate::{settings_window, updates};

/// In percent.
pub const USUAL: u16 = 100;
/// GPUI lets nobody wrap its window system for Windows without the crate `windows`.
pub const SIZES: &[u16] = match cfg!(windows) {
    true => &[USUAL],
    false => &[USUAL, 110, 125, 150, 175, 200],
};

/// How often Moss looks whether a window has left full screen.
const LOOK: Duration = Duration::from_secs(1);

/// Instead of `gpui_platform::application`, so that all windows follow `size`.
pub fn application(size: &InterfaceSize) -> Application {
    let real = gpui_platform::current_platform(false);
    #[cfg(not(windows))]
    let real = std::rc::Rc::new(platform::ScaledPlatform {
        real,
        size: size.clone(),
    });
    #[cfg(windows)]
    let _ = size;
    Application::with_platform(real)
}

/// Before the first window opens. From then on, the windows follow the settings and the screens.
pub fn follow(settings: &Entity<Settings>, cx: &mut App) {
    cx.default_global::<InterfaceSize>();
    let mut chosen = settings.read(cx).interface_size;
    apply(chosen, cx);
    cx.observe(settings, move |settings, cx| {
        // The Dock can have taken room since then. Another setting is no reason to shrink.
        let before = std::mem::replace(&mut chosen, settings.read(cx).interface_size);
        if chosen != before {
            apply(chosen, cx);
        }
    })
    .detach();
    let settings = settings.clone();
    cx.observe_displays(move |_, cx| apply(settings.read(cx).interface_size, cx))
        .detach();
}

/// If the smallest window of a song has room on one of the screens then.
fn fits(percent: u16, cx: &App) -> bool {
    let needed = MIN_WINDOW.map(|v| v * (f32::from(percent) / 100.0));
    let has_room = |it: &Size<Pixels>| needed.width <= it.width && needed.height <= it.height;
    let screens = screens(cx);
    percent == USUAL || screens.is_empty() || screens.iter().any(has_room)
}

/// What a person can choose. The Dock can have taken the room of the running size since then.
pub fn offered(cx: &App) -> Vec<u16> {
    let sizes = SIZES.iter().copied();
    sizes
        .filter(|it| fits(*it, cx) || *it == running(cx))
        .collect()
}

/// What counts of a choice. A screen can be gone since then, and it can come back.
fn fitting(chosen: u16, cx: &App) -> u16 {
    let sizes = SIZES.iter().copied();
    let fitting = sizes.filter(|it| *it <= chosen && fits(*it, cx));
    fitting.max().unwrap_or(USUAL)
}

/// Points of the system for one point of Moss.
pub fn factor(chosen: u16, cx: &App) -> f32 {
    f32::from(fitting(chosen, cx)) / 100.0
}

/// In percent, as all windows have it now.
pub fn running(cx: &App) -> u16 {
    (of(cx).factor() * 100.0).round() as u16
}

/// The size of the screen that `window` is on, unless Moss does not know it.
pub fn room(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    let of_window = window.display(cx).map(|it| it.visible_bounds().size);
    #[cfg(any(test, feature = "drive"))]
    let of_window = cx.try_global::<Screen>().map(|it| it.0).or(of_window);
    of_window.map(|it| it.map(|v| of(cx).to_moss(v)))
}

/// Without the menu bar and the Dock, in points of the system.
fn screens(cx: &App) -> Vec<Size<Pixels>> {
    #[cfg(any(test, feature = "drive"))]
    if let Some(screen) = cx.try_global::<Screen>() {
        return vec![screen.0];
    }
    let displays = cx.displays();
    displays.iter().map(|it| it.visible_bounds().size).collect()
}

/// Instead of the one of 1920 × 1080 points that every hidden Moss and every test has.
#[cfg(any(test, feature = "drive"))]
pub struct Screen(pub Size<Pixels>);
#[cfg(any(test, feature = "drive"))]
impl gpui::Global for Screen {}

/// In the middle of the screen, and not larger than it. `Bounds::centered` would count in points
/// of the system.
pub fn centered(size: Size<Pixels>, cx: &App) -> WindowBounds {
    let of_system = cx.primary_display().map(|it| it.visible_bounds());
    #[cfg(any(test, feature = "drive"))]
    let of_system = match cx.try_global::<Screen>() {
        Some(screen) => Some(Bounds::new(Point::default(), screen.0)),
        None => of_system,
    };
    let factor = of(cx);
    WindowBounds::Windowed(match of_system {
        Some(screen) => {
            let screen = screen.map(|v| factor.to_moss(v));
            Bounds::centered_at(screen.center(), size.min(&screen.size))
        }
        None => Bounds::new(Point::default(), size),
    })
}

/// macOS does not enlarge its three buttons. They stay in the middle of where they are otherwise.
pub fn window_buttons((x, y): (f32, f32), cx: &App) -> Point<Pixels> {
    const HALF: f32 = 7.0;
    let half = HALF / of(cx).factor();
    point(px(x + HALF - half), px(y + HALF - half))
}

/// What a window needs when the interface changes its size.
struct Needs {
    least: Size<Pixels>,
    /// It is as large as what it shows. Others keep their size on the screen.
    fits_its_contents: bool,
    #[cfg_attr(not(target_os = "macos"), expect(dead_code))]
    buttons: Option<(f32, f32)>,
}

fn needs(window: AnyWindowHandle) -> Option<Needs> {
    let (least, fits_its_contents, buttons) = if window.downcast::<ProjectWindow>().is_some() {
        (MIN_WINDOW, false, Some(crate::application::BUTTONS))
    } else if window.downcast::<StartWindow>().is_some() {
        (MIN_START_WINDOW, true, Some(crate::start_window::BUTTONS))
    } else if window
        .downcast::<settings_window::SettingsWindow>()
        .is_some()
    {
        (settings_window::MIN_SIZE, true, None)
    } else if window.downcast::<updates::NotesWindow>().is_some() {
        (updates::MIN_SIZE, true, None)
    } else {
        return None;
    };
    Some(Needs {
        least,
        fits_its_contents,
        buttons,
    })
}

/// Nothing happens if the windows have this size already.
pub fn apply(chosen: u16, cx: &mut App) {
    let size = of(cx);
    let (before, now) = (size.factor(), factor(chosen, cx));
    if before == now {
        return;
    }
    size.set(now);
    for window in cx.windows() {
        // One that is closing just now needs nothing.
        let _ = resize(window, before / now, cx);
    }
}

fn resize(handle: AnyWindowHandle, change: f32, cx: &mut App) -> gpui::Result<()> {
    handle.update(cx, |_, window, cx| {
        let contents = window.viewport_size();
        window.bounds_changed(cx);
        if window.viewport_size() == contents {
            // The window system for tests does not know the factor.
            window.resize(contents.map(|v| v * change));
            window.bounds_changed(cx);
        }
        let Some(needs) = needs(handle) else { return };
        #[cfg(target_os = "macos")]
        if let Some(place) = needs.buttons {
            window.set_traffic_light_position(window_buttons(place, cx));
        }
        let wanted = match needs.fits_its_contents {
            true => contents,
            false => window.viewport_size().max(&needs.least),
        };
        settle(wanted, needs.least, window, cx);
        if !is_free(window) {
            settle_later(needs.least, window, cx);
        }
    })
}

fn is_free(window: &Window) -> bool {
    !window.is_fullscreen() && !window.is_maximized()
}

fn settle(wanted: Size<Pixels>, least: Size<Pixels>, window: &mut Window, cx: &mut App) {
    // Another screen can be the one with room for this size.
    let room = room(window, cx);
    let within = |it: Size<Pixels>| room.map_or(it, |room| it.min(&room));
    let wanted = within(wanted);
    let is_resized = is_free(window) && wanted != window.viewport_size();
    if is_resized {
        window.resize(wanted);
        window.bounds_changed(cx);
    }
    #[cfg(target_os = "macos")]
    {
        let least = within(least).map(|v| of(cx).to_system(v));
        crate::macos::settle_window(window, least, is_resized, cx);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = least;
}

/// After full screen, a window is as large on the screen as before it. By then that can be too
/// little for what it shows.
fn settle_later(least: Size<Pixels>, window: &Window, cx: &App) {
    let wait = async move |cx: &mut AsyncWindowContext| {
        loop {
            cx.background_executor().timer(LOOK).await;
            if cx.update(|window, _| is_free(window))? {
                break;
            }
        }
        // The system can still be on its way there.
        cx.background_executor().timer(LOOK).await;
        cx.update(|window, cx| settle(window.viewport_size().max(&least), least, window, cx))
    };
    // Without the window there is nothing to do.
    window.spawn(cx, wait).detach();
}
