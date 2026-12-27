//! The view of a VST3 plug-in in Steinberg's wrapper for Audio Units, as far as
//! its size goes. This plug-in makes its own view as large as the one it gets,
//! and others may not. The outer view follows its window, for `ask`.

use objc2::rc::Retained;
use objc2::{
    ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send, runtime::NSObject,
};
use objc2_app_kit::{NSAutoresizingMaskOptions as Mask, NSView};
use objc2_audio_toolbox::AudioUnit;
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::cell::{Cell, RefCell};

thread_local! {
    /// The view of the plug-in itself, inside the one that the host gets.
    static INNER: RefCell<Option<Retained<NSView>>> = const { RefCell::new(None) };
    /// The size that the plug-in was told last.
    static TOLD: Cell<NSSize> = const { Cell::new(NSSize::ZERO) };
}

define_class!(
    // SAFETY: NSView has no subclassing requirements.
    #[unsafe(super(NSView))]
    #[name = "MossTestWrapperView"]
    struct Wrapper;

    impl Wrapper {
        /// The only place where the plug-in is told its size.
        #[unsafe(method(setFrame:))]
        fn set_frame(&self, frame: NSRect) {
            // SAFETY: forwards the same frame to NSView.
            let _: () = unsafe { msg_send![super(self), setFrame: frame] };
            TOLD.set(frame.size);
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[name = "MossTestViewFactory"]
    struct Factory;

    impl Factory {
        /// Puts the plug-in into a view of the preferred size, and only then
        /// gives that view the size that the plug-in wants.
        #[unsafe(method_id(uiViewForAudioUnit:withSize:))]
        fn view(&self, _: AudioUnit, preferred: NSSize) -> Retained<NSView> {
            let main = MainThreadMarker::new().unwrap();
            let frame = NSRect::new(NSPoint::ZERO, preferred);
            // SAFETY: the designated initialiser of NSView.
            let wrapper: Retained<Wrapper> =
                unsafe { msg_send![Wrapper::alloc(main), initWithFrame: frame] };
            wrapper.setAutoresizingMask(Mask::ViewWidthSizable | Mask::ViewHeightSizable);
            let inner = NSView::initWithFrame(NSView::alloc(main), frame);
            inner.setAutoresizingMask(Mask::all());
            wrapper.addSubview(&inner);
            resize(&wrapper, 1014., 804.);
            INNER.set(Some(inner));
            Retained::into_super(wrapper)
        }
    }
);

/// What the unit answers for `kAudioUnitProperty_CocoaUI`.
pub fn factory() -> (Retained<NSURL>, Retained<NSString>) {
    let class = Factory::class().name().to_str().unwrap();
    let bundle = NSBundle::mainBundle().bundleURL();
    (bundle, NSString::from_str(class))
}

fn resize(wrapper: &NSView, width: f64, height: f64) {
    wrapper.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(width, height)));
}

fn outside(view: &NSView) -> Retained<NSView> {
    // SAFETY: the views live as long as the editor, on this thread.
    unsafe { view.superview() }.unwrap()
}

/// The plug-in asks for another size by itself.
pub fn ask() {
    INNER.with_borrow(|inner| resize(&outside(inner.as_ref().unwrap()), 700., 500.));
}

/// The size and the place of the plug-in's own view, the sizes of the host's
/// view around it and of its window, and the size that the plug-in was told last.
pub fn shown() -> String {
    let (NSRect { origin, size }, host, window) = INNER.with_borrow(|inner| {
        let inner = inner.as_ref().unwrap();
        let content = inner.window().and_then(|it| it.contentView()).unwrap();
        let host = outside(&outside(inner)).frame().size;
        (inner.frame(), host, content.frame().size)
    });
    let text = |size: NSSize| format!("{} x {}", size.width, size.height);
    let (size, host, window) = (text(size), text(host), text(window));
    let told = text(TOLD.get());
    format!(
        "{size} at {}, {} of {host} in {window}, told {told}",
        origin.x, origin.y
    )
}
