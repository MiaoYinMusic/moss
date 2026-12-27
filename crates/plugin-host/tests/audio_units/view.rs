//! The view of a VST3 plug-in in Steinberg's wrapper for Audio Units, as far as
//! its size goes.

use objc2::rc::Retained;
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, runtime::NSObject};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_audio_toolbox::AudioUnit;
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::cell::RefCell;

thread_local! {
    /// The view of the plug-in itself, inside the one that the host gets.
    static INNER: RefCell<Option<Retained<NSView>>> = const { RefCell::new(None) };
}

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
            let wrapper = NSView::initWithFrame(NSView::alloc(main), frame);
            let inner = NSView::initWithFrame(NSView::alloc(main), frame);
            inner.setAutoresizingMask(NSAutoresizingMaskOptions::all());
            wrapper.addSubview(&inner);
            wrapper.setFrameSize(NSSize::new(1014., 804.));
            INNER.set(Some(inner));
            wrapper
        }
    }
);

/// What the unit answers for `kAudioUnitProperty_CocoaUI`.
pub fn factory() -> (Retained<NSURL>, Retained<NSString>) {
    let class = Factory::class().name().to_str().unwrap();
    let bundle = NSBundle::mainBundle().bundleURL();
    (bundle, NSString::from_str(class))
}

/// The size and the place of the plug-in's own view.
pub fn shown() -> String {
    let frame = INNER.with_borrow(|inner| inner.as_ref().unwrap().frame());
    let NSRect { origin, size } = frame;
    let (width, height) = (size.width, size.height);
    format!("{width} x {height} at {}, {}", origin.x, origin.y)
}
