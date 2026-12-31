use gpui::{TestAppContext, size};

use super::*;

fn percent(size: u16) -> InterfaceSize {
    let factor = InterfaceSize::default();
    factor.set(f32::from(size) / 100.0);
    factor
}

#[test]
fn a_window_of_whole_points_comes_back_the_same_from_every_size() {
    for size in [100, 110, 125, 150, 175, 200].map(percent) {
        for v in (0..12000).map(|v| px(v as f32 / 4.0)) {
            assert_eq!(size.to_system(size.to_moss(v)), v);
        }
    }
    // Not even a float may change at the usual size.
    let odd = px(1234.56);
    let usual = percent(USUAL);
    assert_eq!((usual.to_system(odd), usual.to_moss(odd)), (odd, odd));
}

#[gpui::test]
fn only_sizes_with_room_for_a_song_are_offered(cx: &mut TestAppContext) {
    let offered = |width: f32, height: f32| {
        cx.update(|cx| {
            cx.set_global(Screen(size(px(width), px(height))));
            offered(cx)
        })
    };
    if cfg!(windows) {
        return assert_eq!(offered(3840., 2160.), [100]);
    }
    assert_eq!(offered(3840., 2120.), [100, 110, 125, 150, 175, 200]);
    // Very wide, but too low.
    assert_eq!(offered(3840., 800.), [100, 110, 125, 150]);
    assert_eq!(offered(1512., 890.), [100, 110, 125]);
    assert_eq!(offered(1024., 700.), [100], "that one always");
}

#[gpui::test]
fn a_chosen_size_waits_for_a_screen_with_room(cx: &mut TestAppContext) {
    let fitting = |width: f32, chosen: u16| {
        cx.update(|cx| {
            cx.set_global(Screen(size(px(width), px(2000.))));
            fitting(chosen, cx)
        })
    };
    let sizes = [
        fitting(3840., 200),
        fitting(1512., 200),
        fitting(1512., 110),
    ];
    assert_eq!(
        sizes,
        if cfg!(windows) {
            [100; 3]
        } else {
            [200, 125, 110]
        }
    );
}

#[gpui::test]
fn a_window_opens_in_the_middle_and_not_beyond_the_screen(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Screen(size(px(3000.), px(1500.))));
        cx.set_global(percent(150));
        let place = |width: f32, height: f32| {
            let bounds = centered(size(px(width), px(height)), cx).get_bounds();
            let v = [
                bounds.left(),
                bounds.top(),
                bounds.size.width,
                bounds.size.height,
            ];
            v.map(f32::from)
        };
        assert_eq!(place(1000., 600.), [500., 200., 1000., 600.]);
        assert_eq!(place(2400., 1200.), [0., 0., 2000., 1000.]);
    });
}

#[gpui::test]
fn the_buttons_of_macos_stay_in_the_middle_of_their_row(cx: &mut TestAppContext) {
    let middle = |size: u16| {
        cx.update(|cx| {
            let size = percent(size);
            cx.set_global(size.clone());
            // They have 14 points of the system each.
            let at = window_buttons((13., 7.), cx);
            at.map(|v| f32::from(size.to_moss(size.to_system(v) + px(7.))))
        })
    };
    assert_eq!(middle(100), point(20., 14.));
    for size in [150, 200] {
        let Point { x, y } = middle(size);
        assert!((x - 20.).abs() < 0.02 && (y - 14.).abs() < 0.02, "{x} {y}");
    }
}

#[cfg(not(windows))]
mod window_system {
    // GPUI has another one.
    use std::cell::RefCell;
    use std::prelude::v1::test;
    use std::rc::Rc;
    use std::sync::Arc;

    use futures_channel::oneshot::Receiver;
    use gpui::*;
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
    };

    use super::super::platform::{ScaledWindow, input_to_moss, window_to_system};
    use super::*;

    type Kept<F> = RefCell<Option<Box<F>>>;

    /// What the real window has heard, and how to speak as it does.
    #[derive(Default)]
    struct Heard {
        lengths: RefCell<Vec<(&'static str, Vec<f32>)>>,
        resized: Kept<dyn FnMut(Size<Pixels>, f32)>,
        input: Kept<dyn FnMut(PlatformInput) -> DispatchEventResult>,
        native_view: Kept<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    }

    struct Real(Rc<Heard>);

    impl Real {
        fn hear(&self, name: &'static str, lengths: &[Pixels]) {
            let lengths = lengths.iter().map(|v| f32::from(*v)).collect();
            self.0.lengths.borrow_mut().push((name, lengths));
        }
    }

    impl HasWindowHandle for Real {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::NotSupported)
        }
    }

    impl HasDisplayHandle for Real {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Err(HandleError::NotSupported)
        }
    }

    macro_rules! not_asked {
        ($(fn $name:ident($($argument:ty),*) $(-> $result:ty)?;)*) => {$(
            fn $name(&self, $(_: $argument),*) $(-> $result)? {
                unimplemented!()
            }
        )*};
    }

    impl PlatformWindow for Real {
        fn bounds(&self) -> Bounds<Pixels> {
            of_four([60., 30., 300., 150.])
        }
        fn window_bounds(&self) -> WindowBounds {
            WindowBounds::Maximized(self.bounds())
        }
        fn inner_window_bounds(&self) -> WindowBounds {
            WindowBounds::Fullscreen(self.bounds())
        }
        fn content_size(&self) -> Size<Pixels> {
            self.bounds().size
        }
        fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
            self.bounds()
        }
        fn scale_factor(&self) -> f32 {
            2.0
        }
        fn mouse_position(&self) -> Point<Pixels> {
            self.bounds().origin
        }
        fn insets(&self) -> WindowInsets {
            WindowInsets {
                safe_area: Edges::all(px(30.)),
                ime: Edges::all(px(60.)),
                corner_radii: Corners::all(px(15.)),
            }
        }
        fn resize(&mut self, size: Size<Pixels>) {
            self.hear("resize", &[size.width, size.height]);
        }
        fn show_window_menu(&self, position: Point<Pixels>) {
            self.hear("menu", &[position.x, position.y]);
        }
        #[cfg(target_os = "macos")]
        fn set_traffic_light_position(&self, position: Point<Pixels>) {
            self.hear("buttons", &[position.x, position.y]);
        }
        fn set_exclusive_zone(&self, zone: Pixels) {
            self.hear("zone", &[zone]);
        }
        fn set_client_inset(&self, inset: Pixels) {
            self.hear("inset", &[inset]);
        }
        fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
            self.hear("radii", &[radii.top_left, radii.bottom_right]);
        }
        fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
            for it in region.unwrap() {
                self.hear("region", &four(*it));
            }
        }
        fn update_ime_position(&self, bounds: Bounds<Pixels>) {
            self.hear("input method", &four(bounds));
        }
        fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
            *self.0.resized.borrow_mut() = Some(callback);
        }
        fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
            *self.0.input.borrow_mut() = Some(callback);
        }
        fn on_hit_test_native_view(
            &self,
            callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
        ) {
            *self.0.native_view.borrow_mut() = Some(callback);
        }

        fn set_input_handler(&mut self, _: PlatformInputHandler) {
            unimplemented!()
        }
        fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
            unimplemented!()
        }
        fn set_title(&mut self, _: &str) {
            unimplemented!()
        }
        not_asked! {
            fn is_maximized() -> bool;
            fn appearance() -> WindowAppearance;
            fn display() -> Option<Rc<dyn PlatformDisplay>>;
            fn modifiers() -> Modifiers;
            fn capslock() -> Capslock;
            fn prompt(PromptLevel, &str, Option<&str>, &[PromptButton]) -> Option<Receiver<usize>>;
            fn activate();
            fn is_active() -> bool;
            fn visibility() -> WindowVisibility;
            fn is_hovered() -> bool;
            fn background_appearance() -> WindowBackgroundAppearance;
            fn set_background_appearance(WindowBackgroundAppearance);
            fn minimize();
            fn zoom();
            fn toggle_fullscreen();
            fn is_fullscreen() -> bool;
            fn on_request_frame(Box<dyn FnMut(RequestFrameOptions)>);
            fn on_active_status_change(Box<dyn FnMut(bool)>);
            fn on_visibility_change(Box<dyn FnMut(WindowVisibility)>);
            fn on_hover_status_change(Box<dyn FnMut(bool)>);
            fn on_moved(Box<dyn FnMut()>);
            fn on_display_changed(Box<dyn FnMut()>);
            fn on_should_close(Box<dyn FnMut() -> bool>);
            fn on_hit_test_window_control(Box<dyn FnMut() -> Option<WindowControlArea>>);
            fn on_close(Box<dyn FnOnce()>);
            fn on_appearance_changed(Box<dyn FnMut()>);
            fn draw(&Scene);
            fn sprite_atlas() -> Arc<dyn PlatformAtlas>;
            fn is_subpixel_rendering_supported() -> bool;
            fn gpu_specs() -> Option<GpuSpecs>;
        }
    }

    fn of_four([x, y, width, height]: [f32; 4]) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn four(it: Bounds<Pixels>) -> [Pixels; 4] {
        [it.origin.x, it.origin.y, it.size.width, it.size.height]
    }

    fn window(percent_of_usual: u16) -> (ScaledWindow, Rc<Heard>) {
        let heard = Rc::new(Heard::default());
        let real = Box::new(Real(heard.clone()));
        let size = percent(percent_of_usual);
        (ScaledWindow { real, size }, heard)
    }

    /// The real numbers are those of the usual size, and at 150 % two thirds of them.
    fn at_both_sizes(check: impl Fn(u16, f32)) {
        check(USUAL, 1.0);
        check(150, 1.5);
    }

    #[test]
    fn a_window_tells_its_lengths_in_points_of_moss() {
        at_both_sizes(|percent, by| {
            let (window, _) = window(percent);
            let bounds = of_four([60. / by, 30. / by, 300. / by, 150. / by]);
            assert_eq!(window.bounds(), bounds);
            assert_eq!(window.window_bounds(), WindowBounds::Maximized(bounds));
            let inner = window.inner_window_bounds();
            assert_eq!(inner, WindowBounds::Fullscreen(bounds));
            assert_eq!(window.content_size(), bounds.size);
            assert_eq!(window.visual_viewport_bounds(), bounds);
            assert_eq!(window.mouse_position(), bounds.origin);
            let insets = window.insets();
            assert_eq!(insets.safe_area, Edges::all(px(30. / by)));
            assert_eq!(insets.ime, Edges::all(px(60. / by)));
            assert_eq!(insets.corner_radii, Corners::all(px(15. / by)));
            // The same pixels as before.
            assert_eq!(window.scale_factor(), 2.0 * by);
            let pixels = window.content_size().width * window.scale_factor();
            assert_eq!(pixels, px(600.));
        });
    }

    #[test]
    fn a_window_hears_lengths_in_points_of_the_system() {
        at_both_sizes(|percent, by| {
            let (mut window, heard) = window(percent);
            window.resize(size(px(200.), px(100.)));
            window.show_window_menu(point(px(20.), px(10.)));
            #[cfg(target_os = "macos")]
            window.set_traffic_light_position(point(px(12.), px(6.)));
            window.set_exclusive_zone(px(40.));
            window.set_client_inset(px(10.));
            window.set_client_corner_radii(Corners::all(px(8.)));
            window.set_input_region(Some(&[of_four([2., 4., 6., 8.])]));
            // The text field has converted that already.
            window.update_ime_position(of_four([2., 4., 6., 8.]));
            let expected = [
                ("resize", vec![200. * by, 100. * by]),
                ("menu", vec![20. * by, 10. * by]),
                #[cfg(target_os = "macos")]
                ("buttons", vec![12. * by, 6. * by]),
                ("zone", vec![40. * by]),
                ("inset", vec![10. * by]),
                ("radii", vec![8. * by, 8. * by]),
                ("region", vec![2. * by, 4. * by, 6. * by, 8. * by]),
                ("input method", vec![2., 4., 6., 8.]),
            ];
            assert_eq!(*heard.lengths.borrow(), expected);
        });
    }

    #[test]
    fn a_window_passes_on_what_the_system_reports_in_points_of_moss() {
        at_both_sizes(|percent, by| {
            let (window, heard) = window(percent);
            let seen = Rc::new(RefCell::new(Vec::new()));
            let see = |_: ()| {
                let seen = seen.clone();
                move |v: Vec<Pixels>| seen.borrow_mut().extend(v.into_iter().map(f32::from))
            };
            let (size_seen, input_seen, view_seen) = (see(()), see(()), see(()));
            window.on_resize(Box::new(move |size, scale| {
                size_seen(vec![size.width, size.height, px(scale)]);
            }));
            window.on_input(Box::new(move |input| {
                let PlatformInput::MouseMove(event) = input else {
                    panic!()
                };
                input_seen(vec![event.position.x, event.position.y]);
                DispatchEventResult::default()
            }));
            window.on_hit_test_native_view(Box::new(move |at| {
                view_seen(vec![at.x, at.y]);
                None
            }));
            let at = point(px(30.), px(15.));
            heard.resized.borrow_mut().as_mut().unwrap()(size(px(300.), px(150.)), 2.);
            let moved = MouseMoveEvent {
                position: at,
                ..Default::default()
            };
            heard.input.borrow_mut().as_mut().unwrap()(PlatformInput::MouseMove(moved));
            heard.native_view.borrow_mut().as_mut().unwrap()(at);
            let expected = [
                300. / by,
                150. / by,
                2. * by,
                30. / by,
                15. / by,
                30. / by,
                15. / by,
            ];
            assert_eq!(*seen.borrow(), expected);
        });
    }

    #[test]
    fn every_event_with_a_place_is_converted() {
        let position = point(px(30.), px(15.));
        let start_position = point(px(60.), px(45.));
        let places = |input: PlatformInput| -> Vec<Point<Pixels>> {
            match input {
                PlatformInput::MouseDown(it) => vec![it.position],
                PlatformInput::MouseUp(it) => vec![it.position],
                PlatformInput::MousePressure(it) => vec![it.position],
                PlatformInput::MouseMove(it) => vec![it.position],
                PlatformInput::MouseExited(it) => vec![it.position],
                PlatformInput::Pinch(it) => vec![it.position],
                PlatformInput::BackGesture(it) => vec![it.start_position],
                PlatformInput::LongPress(it) => vec![it.start_position, it.position],
                PlatformInput::TouchDrag(it) => vec![it.start_position, it.position],
                PlatformInput::Touch(it) => vec![it.position, it.predicted_position.unwrap()],
                PlatformInput::Scroll(it) => match it.delta {
                    ScrollDelta::Pixels(delta) => vec![it.position, delta],
                    // Lines have no length.
                    ScrollDelta::Lines(delta) => {
                        assert_eq!(delta, point(2., -3.));
                        vec![it.position]
                    }
                },
                PlatformInput::FileDrop(
                    FileDropEvent::Entered { position, .. }
                    | FileDropEvent::Pending { position }
                    | FileDropEvent::Submit { position },
                ) => vec![position],
                _ => unreachable!(),
            }
        };
        let scroll = |delta| {
            PlatformInput::Scroll(ScrollEvent {
                position,
                delta,
                ..Default::default()
            })
        };
        let events = [
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::MousePressure(MousePressureEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::MouseExited(MouseExitEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::Pinch(PinchEvent {
                position,
                ..Default::default()
            }),
            PlatformInput::BackGesture(BackGestureEvent {
                start_position,
                ..Default::default()
            }),
            PlatformInput::LongPress(LongPressEvent {
                start_position,
                position,
                ..Default::default()
            }),
            PlatformInput::TouchDrag(TouchDragEvent {
                start_position,
                position,
                phase: TouchPhase::Started,
            }),
            PlatformInput::Touch(TouchEvent {
                position,
                predicted_position: Some(start_position),
                ..Default::default()
            }),
            scroll(ScrollDelta::Pixels(start_position)),
            scroll(ScrollDelta::Lines(point(2., -3.))),
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position,
                paths: Default::default(),
            }),
            PlatformInput::FileDrop(FileDropEvent::Pending { position }),
            PlatformInput::FileDrop(FileDropEvent::Submit { position }),
        ];
        at_both_sizes(|percent_of_usual, by| {
            for event in &events {
                let size = percent(percent_of_usual);
                let expected: Vec<_> = (places(event.clone()).into_iter())
                    .map(|it| it.map(|v| px(f32::from(v) / by)))
                    .collect();
                assert_eq!(places(input_to_moss(event.clone(), &size)), expected);
            }
        });
    }

    #[gpui::test]
    fn a_window_opens_in_points_of_the_system(cx: &mut gpui::TestAppContext) {
        let parent = cx.add_empty_window().window_handle();
        at_both_sizes(|percent_of_usual, by| {
            let mut options = WindowParams {
                bounds: of_four([20., 10., 200., 100.]),
                titlebar: Some(TitlebarOptions {
                    traffic_light_position: Some(point(px(12.), px(6.))),
                    ..Default::default()
                }),
                kind: WindowKind::AnchoredPopup(popup::PopupOptions {
                    parent,
                    anchor_rect: of_four([2., 4., 6., 8.]),
                    anchor: Default::default(),
                    gravity: Default::default(),
                    constraint_adjustment: Default::default(),
                    offset: point(px(2.), px(4.)),
                    grab: false,
                }),
                is_movable: true,
                app_owns_titlebar_drag: true,
                is_resizable: true,
                is_minimizable: true,
                focus: true,
                show: true,
                icon: None,
                display_id: None,
                app_id: None,
                window_min_size: Some(size(px(100.), px(50.))),
                #[cfg(target_os = "macos")]
                tabbing_identifier: None,
                #[cfg(target_os = "macos")]
                use_display_p3: false,
            };
            window_to_system(&mut options, &percent(percent_of_usual));
            assert_eq!(
                options.bounds,
                of_four([20., 10., 200., 100.].map(|v| v * by))
            );
            let least = size(px(100. * by), px(50. * by));
            assert_eq!(options.window_min_size, Some(least));
            let buttons = options.titlebar.unwrap().traffic_light_position;
            assert_eq!(buttons, Some(point(px(12. * by), px(6. * by))));
            let WindowKind::AnchoredPopup(popup) = options.kind else {
                panic!()
            };
            assert_eq!(popup.anchor_rect, of_four([2., 4., 6., 8.].map(|v| v * by)));
            assert_eq!(popup.offset, point(px(2. * by), px(4. * by)));
        });
    }
}
