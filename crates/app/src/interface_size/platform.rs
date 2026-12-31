//! The window system as GPUI sees it: each point of Moss is larger than one of the system.
//!
//! GPUI lays out, draws and hears the mouse in the points that its window reports, and draws with
//! the scale that it reports. So it is enough to divide the one and to multiply the other. The
//! pixels stay the same, and whatever counts in pixels needs nothing.
//!
//! A method with a default that is missing here is lost without an error. After an update of GPUI,
//! `cargo clippy -p moss --bin moss -- -W clippy::missing_trait_methods` names those. Only
//! `update_jump_list` is missing on purpose, because nothing but Windows has it.

use std::any::Any;
use std::ffi::{OsString, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use futures_channel::oneshot::Receiver;
use gpui::*;
use moss_ui_kit::interface_size::InterfaceSize;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use serde_json::Value;

/// Methods without a length.
macro_rules! pass_on {
    ($($(#[$attribute:meta])* fn $name:ident($($argument:ident: $type:ty),*) $(-> $result:ty)?;)*) => {$(
        $(#[$attribute])*
        fn $name(&self, $($argument: $type),*) $(-> $result)? {
            self.real.$name($($argument),*)
        }
    )*};
}

/// The same for those that change the window.
macro_rules! pass_on_mut {
    ($(fn $name:ident($($argument:ident: $type:ty),*) $(-> $result:ty)?;)*) => {$(
        fn $name(&mut self, $($argument: $type),*) $(-> $result)? {
            self.real.$name($($argument),*)
        }
    )*};
}

/// The displays stay those of the system, because GPUI does not pass on the type of their `uuid`.
/// Whoever asks one for its size has to convert it.
pub struct ScaledPlatform {
    pub real: Rc<dyn Platform>,
    pub size: InterfaceSize,
}

impl Platform for ScaledPlatform {
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        mut options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let size = self.size.clone();
        window_to_system(&mut options, &size);
        let real = self.real.open_window(handle, options)?;
        Ok(Box::new(ScaledWindow { real, size }))
    }

    pass_on! {
        fn platform_info() -> PlatformInfo;
        fn background_executor() -> BackgroundExecutor;
        fn foreground_executor() -> ForegroundExecutor;
        fn text_system() -> Arc<dyn PlatformTextSystem>;
        fn run(on_finish_launching: Box<dyn 'static + FnOnce()>);
        fn quit();
        fn set_initial_windowing(request: WindowingRequest);
        fn request_windowing(request: WindowingRequest) -> Task<Result<()>>;
        fn restart(binary_path: Option<PathBuf>, arguments: Vec<OsString>);
        fn activate(ignoring_other_apps: bool);
        fn set_activation_policy(policy: ActivationPolicy);
        fn hide();
        fn hide_other_apps();
        fn unhide_other_apps();
        fn displays() -> Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display() -> Option<Rc<dyn PlatformDisplay>>;
        fn on_displays_changed(callback: Box<dyn FnMut()>);
        fn active_window() -> Option<AnyWindowHandle>;
        fn window_stack() -> Option<Vec<AnyWindowHandle>>;
        fn is_screen_capture_supported() -> bool;
        fn screen_capture_sources() -> Receiver<Result<Vec<Rc<dyn ScreenCaptureSource>>>>;
        fn window_appearance() -> WindowAppearance;
        fn set_window_appearance(appearance: Option<WindowAppearance>);
        fn button_layout() -> Option<WindowButtonLayout>;
        fn text_scale_factor() -> f32;
        fn on_text_scale_factor_change(callback: Box<dyn FnMut()>);
        fn open_url(url: &str);
        fn on_open_urls(callback: Box<dyn FnMut(Vec<String>)>);
        fn register_url_scheme(url: &str) -> Task<Result<()>>;
        fn prompt_for_paths(options: PathPromptOptions) -> Receiver<Result<Option<Vec<PathBuf>>>>;
        fn prompt_for_new_path(directory: &Path, suggested_name: Option<&str>) -> Receiver<Result<Option<PathBuf>>>;
        fn can_select_mixed_files_and_dirs() -> bool;
        fn reveal_path(path: &Path);
        fn open_with_system(path: &Path);
        fn on_quit(callback: Box<dyn FnMut() -> bool>);
        fn on_reopen(callback: Box<dyn FnMut()>);
        fn on_system_sleep(callback: Box<dyn FnMut()>);
        fn on_system_wake(callback: Box<dyn FnMut()>);
        fn on_app_lifecycle(callback: Box<dyn FnMut(AppLifecyclePhase)>);
        fn on_memory_warning(callback: Box<dyn FnMut()>);
        fn gestures() -> Option<Rc<dyn PlatformGestures>>;
        fn set_menus(menus: Vec<Menu>, keymap: &Keymap);
        fn get_menus() -> Option<Vec<OwnedMenu>>;
        fn set_dock_menu(menu: Vec<MenuItem>, keymap: &Keymap);
        fn perform_dock_menu_action(action: usize);
        fn add_recent_document(path: &Path);
        fn on_app_menu_action(callback: Box<dyn FnMut(&dyn Action)>);
        fn on_will_open_app_menu(callback: Box<dyn FnMut()>);
        fn on_validate_app_menu_command(callback: Box<dyn FnMut(&dyn Action) -> bool>);
        fn debug_state() -> Value;
        fn thermal_state() -> ThermalState;
        fn on_thermal_state_change(callback: Box<dyn FnMut()>);
        fn prevent_idle_sleep(reason: &str) -> Task<Result<ActivityGuard>>;
        fn power_mode() -> PowerMode;
        fn on_power_mode_change(callback: Box<dyn FnMut()>);
        fn set_app_identity(identifier: &str, name: &str);
        fn show_system_notification(notification: SystemNotification);
        fn dismiss_system_notification(tag: &str) -> Task<()>;
        fn on_system_notification_response(callback: Box<dyn FnMut(SystemNotificationResponse)>);
        fn compositor_name() -> &'static str;
        fn graphical_environment() -> Option<GraphicalEnvironment>;
        fn app_path() -> Result<PathBuf>;
        fn path_for_auxiliary_executable(name: &str) -> Result<PathBuf>;
        fn set_cursor_style(style: CursorStyle);
        fn hide_cursor_until_mouse_moves();
        fn is_cursor_visible() -> bool;
        fn should_auto_hide_scrollbars() -> bool;
        fn read_from_clipboard() -> Option<ClipboardItem>;
        fn write_to_clipboard(item: ClipboardItem);
        fn read_from_clipboard_async() -> Task<Result<Option<ClipboardItem>, ClipboardReadError>>;
        #[cfg(target_os = "linux")]
        fn read_from_primary() -> Option<ClipboardItem>;
        #[cfg(target_os = "linux")]
        fn write_to_primary(item: ClipboardItem);
        #[cfg(target_os = "macos")]
        fn read_from_find_pasteboard() -> Option<ClipboardItem>;
        #[cfg(target_os = "macos")]
        fn write_to_find_pasteboard(item: ClipboardItem);
        fn write_credentials(url: &str, username: &str, password: &[u8]) -> Task<Result<()>>;
        #[cfg(target_os = "macos")]
        fn write_credentials_if_not_exists(url: &str, username: &str, password: &[u8]) -> Task<Result<bool>>;
        fn read_credentials(url: &str) -> Task<Result<Option<(String, Vec<u8>)>>>;
        fn delete_credentials(url: &str) -> Task<Result<()>>;
        fn keyboard_layout() -> Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper() -> Rc<dyn PlatformKeyboardMapper>;
        fn on_keyboard_layout_change(callback: Box<dyn FnMut()>);
    }
}

/// Moss has no window of the kind `LayerShell`, whose lengths would be missing here.
pub fn window_to_system(options: &mut WindowParams, size: &InterfaceSize) {
    options.bounds = options.bounds.map(|v| size.to_system(v));
    let least = &mut options.window_min_size;
    *least = least.map(|it| it.map(|v| size.to_system(v)));
    if let Some(bar) = &mut options.titlebar {
        let buttons = &mut bar.traffic_light_position;
        *buttons = buttons.map(|it| it.map(|v| size.to_system(v)));
    }
    if let WindowKind::AnchoredPopup(popup) = &mut options.kind {
        popup.anchor_rect = popup.anchor_rect.map(|v| size.to_system(v));
        popup.offset = popup.offset.map(|v| size.to_system(v));
    }
}

/// Text and lines that a wheel counts have no length.
pub fn input_to_moss(mut input: PlatformInput, size: &InterfaceSize) -> PlatformInput {
    let to_moss = |place: &mut Point<Pixels>| *place = place.map(|v| size.to_moss(v));
    match &mut input {
        PlatformInput::KeyDown(_)
        | PlatformInput::KeyUp(_)
        | PlatformInput::ModifiersChanged(_) => {}
        PlatformInput::MouseDown(event) => to_moss(&mut event.position),
        PlatformInput::MouseUp(event) => to_moss(&mut event.position),
        PlatformInput::MousePressure(event) => to_moss(&mut event.position),
        PlatformInput::MouseMove(event) => to_moss(&mut event.position),
        PlatformInput::MouseExited(event) => to_moss(&mut event.position),
        PlatformInput::Scroll(event) => {
            to_moss(&mut event.position);
            if let ScrollDelta::Pixels(delta) = &mut event.delta {
                to_moss(delta);
            }
        }
        PlatformInput::Pinch(event) => to_moss(&mut event.position),
        PlatformInput::BackGesture(event) => to_moss(&mut event.start_position),
        PlatformInput::LongPress(event) => {
            to_moss(&mut event.start_position);
            to_moss(&mut event.position);
        }
        PlatformInput::TouchDrag(event) => {
            to_moss(&mut event.start_position);
            to_moss(&mut event.position);
        }
        PlatformInput::FileDrop(event) => match event {
            FileDropEvent::Entered { position, .. }
            | FileDropEvent::Pending { position }
            | FileDropEvent::Submit { position } => to_moss(position),
            FileDropEvent::Exited | FileDropEvent::Ended => {}
        },
        PlatformInput::Touch(event) => {
            to_moss(&mut event.position);
            event.predicted_position.iter_mut().for_each(to_moss);
        }
    }
    input
}

pub struct ScaledWindow {
    pub real: Box<dyn PlatformWindow>,
    pub size: InterfaceSize,
}

impl ScaledWindow {
    fn window_bounds_to_moss(&self, bounds: WindowBounds) -> WindowBounds {
        let to_moss = |it: Bounds<Pixels>| it.map(|v| self.size.to_moss(v));
        match bounds {
            WindowBounds::Windowed(it) => WindowBounds::Windowed(to_moss(it)),
            WindowBounds::Maximized(it) => WindowBounds::Maximized(to_moss(it)),
            WindowBounds::Fullscreen(it) => WindowBounds::Fullscreen(to_moss(it)),
        }
    }
}

fn insets_to_moss(insets: WindowInsets, size: &InterfaceSize) -> WindowInsets {
    WindowInsets {
        safe_area: insets.safe_area.map(|v| size.to_moss(*v)),
        ime: insets.ime.map(|v| size.to_moss(*v)),
        corner_radii: insets.corner_radii.map(|v| size.to_moss(*v)),
    }
}

impl HasWindowHandle for ScaledWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.real.window_handle()
    }
}

impl HasDisplayHandle for ScaledWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.real.display_handle()
    }
}

impl PlatformWindow for ScaledWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.real.bounds().map(|v| self.size.to_moss(v))
    }

    fn window_bounds(&self) -> WindowBounds {
        self.window_bounds_to_moss(self.real.window_bounds())
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        self.window_bounds_to_moss(self.real.inner_window_bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.real.content_size().map(|v| self.size.to_moss(v))
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        let bounds = self.real.visual_viewport_bounds();
        bounds.map(|v| self.size.to_moss(v))
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.real.resize(size.map(|v| self.size.to_system(v)));
    }

    fn scale_factor(&self) -> f32 {
        self.real.scale_factor() * self.size.factor()
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.real.mouse_position().map(|v| self.size.to_moss(v))
    }

    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        let size = self.size.clone();
        self.real
            .on_input(Box::new(move |input| callback(input_to_moss(input, &size))));
    }

    fn on_resize(&self, mut callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        let size = self.size.clone();
        self.real.on_resize(Box::new(move |content, scale| {
            callback(content.map(|v| size.to_moss(v)), scale * size.factor())
        }));
    }

    unsafe fn attach_native_view(
        &self,
        id: NativeViewId,
        view: NonNull<c_void>,
    ) -> Option<Box<dyn Any>> {
        // SAFETY: the caller has promised the same.
        unsafe { self.real.attach_native_view(id, view) }
    }

    fn on_hit_test_native_view(
        &self,
        mut callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    ) {
        let size = self.size.clone();
        self.real.on_hit_test_native_view(Box::new(move |place| {
            callback(place.map(|v| size.to_moss(v)))
        }));
    }

    #[cfg(target_os = "macos")]
    fn set_traffic_light_position(&self, position: Point<Pixels>) {
        let position = position.map(|v| self.size.to_system(v));
        self.real.set_traffic_light_position(position);
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        let position = position.map(|v| self.size.to_system(v));
        self.real.show_window_menu(position);
    }

    fn set_exclusive_zone(&self, zone: Pixels) {
        self.real.set_exclusive_zone(self.size.to_system(zone));
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        let to_system = |it: &Bounds<Pixels>| it.map(|v| self.size.to_system(v));
        let region: Option<Vec<_>> = region.map(|it| it.iter().map(to_system).collect());
        self.real.set_input_region(region.as_deref());
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.real.set_client_inset(self.size.to_system(inset));
    }

    fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
        let radii = radii.map(|v| self.size.to_system(*v));
        self.real.set_client_corner_radii(radii);
    }

    /// They come from the text field, which counts in points of the system already. The system asks
    /// it again itself, without this window in between.
    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.real.update_ime_position(bounds);
    }

    fn insets(&self) -> WindowInsets {
        insets_to_moss(self.real.insets(), &self.size)
    }

    fn on_insets_changed(&self, mut callback: Box<dyn FnMut(WindowInsets)>) {
        let size = self.size.clone();
        self.real.on_insets_changed(Box::new(move |insets| {
            callback(insets_to_moss(insets, &size))
        }));
    }

    pass_on! {
        fn is_maximized() -> bool;
        fn on_visual_viewport_changed(callback: Box<dyn FnMut()>);
        fn prepare_frame() -> bool;
        fn appearance() -> WindowAppearance;
        fn display() -> Option<Rc<dyn PlatformDisplay>>;
        fn modifiers() -> Modifiers;
        fn capslock() -> Capslock;
        fn prompt(level: PromptLevel, msg: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<Receiver<usize>>;
        fn activate();
        fn request_attention();
        fn is_active() -> bool;
        fn visibility() -> WindowVisibility;
        fn is_hovered() -> bool;
        fn background_appearance() -> WindowBackgroundAppearance;
        fn set_background_appearance(background_appearance: WindowBackgroundAppearance);
        fn minimize();
        fn zoom();
        fn toggle_fullscreen();
        fn is_fullscreen() -> bool;
        fn debug_state() -> Value;
        fn frame_waker() -> Option<Rc<dyn Fn()>>;
        fn on_request_frame(callback: Box<dyn FnMut(RequestFrameOptions)>);
        fn on_active_status_change(callback: Box<dyn FnMut(bool)>);
        fn on_visibility_change(callback: Box<dyn FnMut(WindowVisibility)>);
        fn on_hover_status_change(callback: Box<dyn FnMut(bool)>);
        fn on_moved(callback: Box<dyn FnMut()>);
        fn on_display_changed(callback: Box<dyn FnMut()>);
        fn on_should_close(callback: Box<dyn FnMut() -> bool>);
        fn on_hit_test_window_control(callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
        fn on_close(callback: Box<dyn FnOnce()>);
        fn set_focused_native_view(id: Option<NativeViewId>);
        fn on_native_view_focused(callback: Box<dyn FnMut(NativeViewId)>);
        fn on_key_down_before_native_view(callback: Box<dyn FnMut(KeyDownEvent) -> bool>);
        fn on_appearance_changed(callback: Box<dyn FnMut()>);
        fn on_button_layout_changed(callback: Box<dyn FnMut()>);
        fn draw(scene: &Scene);
        fn schedule_frame();
        fn sprite_atlas() -> Arc<dyn PlatformAtlas>;
        fn is_subpixel_rendering_supported() -> bool;
        fn get_title() -> String;
        fn tabbed_windows() -> Option<Vec<SystemWindowTab>>;
        fn tab_bar_visible() -> bool;
        fn set_document_path(path: Option<&Path>);
        fn can_preview_files() -> bool;
        fn preview_file(path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>);
        fn toggle_simple_fullscreen();
        fn is_simple_fullscreen() -> bool;
        #[cfg(target_os = "macos")]
        fn set_native_titlebar_visibility(visible: bool);
        fn show_character_palette();
        fn titlebar_double_click(is_resizable: bool, is_minimizable: bool);
        fn on_move_tab_to_new_window(callback: Box<dyn FnMut()>);
        fn on_merge_all_windows(callback: Box<dyn FnMut()>);
        fn on_select_previous_tab(callback: Box<dyn FnMut()>);
        fn on_select_next_tab(callback: Box<dyn FnMut()>);
        fn on_toggle_tab_bar(callback: Box<dyn FnMut()>);
        fn merge_all_windows();
        fn move_tab_to_new_window();
        fn toggle_window_tab_overview();
        fn set_tabbing_identifier(identifier: Option<String>);
        fn native_window_state() -> Option<Vec<u8>>;
        fn restore_native_window_state(state: &[u8]);
        fn request_decorations(decorations: WindowDecorations);
        fn start_window_move();
        fn can_start_external_drag() -> bool;
        fn start_external_drag(payload: &ExternalDragPayload) -> bool;
        fn start_window_resize(edge: ResizeEdge);
        #[cfg(target_os = "linux")]
        fn set_exclusive_edge(edge: layer_shell::Anchor);
        fn window_decorations() -> Decorations;
        fn window_controls() -> WindowControls;
        fn gpu_specs() -> Option<GpuSpecs>;
        fn set_back_handler(callback: Box<dyn FnMut()>);
        fn set_back_enabled(enabled: bool);
        fn show_soft_keyboard();
        fn hide_soft_keyboard();
        fn text_input_state_changed(change: TextInputStateChange);
        fn play_system_bell();
        fn a11y_init(callbacks: A11yCallbacks);
        fn a11y_tree_update(tree_update: accesskit::TreeUpdate);
        fn a11y_update_window_bounds();
        #[cfg(any(feature = "capture", feature = "offscreen"))]
        fn render_to_image(scene: &Scene) -> Result<image::RgbaImage>;
    }

    pass_on_mut! {
        fn set_input_handler(input_handler: PlatformInputHandler);
        fn take_input_handler() -> Option<PlatformInputHandler>;
        fn set_text_input_configuration(configuration: TextInputConfiguration);
        fn set_title(title: &str);
        fn set_edited(edited: bool);
        fn set_app_id(app_id: &str);
        fn map_window() -> Result<()>;
    }
}
