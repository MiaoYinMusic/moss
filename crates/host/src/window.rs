//! The native window around a plugin editor. Knows nothing about VST3.

use std::cell::Cell;
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

/// A size in points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

impl From<NSSize> for Size {
    fn from(size: NSSize) -> Self {
        Self {
            width: size.width.round() as i32,
            height: size.height.round() as i32,
        }
    }
}

impl From<Size> for NSSize {
    fn from(size: Size) -> Self {
        NSSize::new(size.width.into(), size.height.into())
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class does not
    // implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    #[name = "MossEditorWindowDelegate"]
    struct Delegate;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signature matches the protocol.
    unsafe impl NSWindowDelegate for Delegate {
        /// The plugin must be detached before its window closes, and an AppKit
        /// callback is no place to call a plugin. So the window stays open until
        /// the next `Plugin::idle`.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _window: &NSWindow) -> bool {
            self.ivars().set(true);
            false
        }
    }
);

/// A titled window with a view for the plugin. Dropping it closes it.
///
/// Main thread only, which the AppKit types enforce.
pub struct EditorWindow {
    window: Retained<NSWindow>,
    /// The plugin's parent view. Separate from the window's content view, which
    /// AppKit resizes before the plugin has agreed.
    container: Retained<NSView>,
    /// `NSWindow` only holds a weak reference.
    delegate: Retained<Delegate>,
}

impl EditorWindow {
    /// Opens a window in the middle of the screen and makes it key.
    pub fn open(title: &str, size: Size, main_thread: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::ZERO, size.into());
        // SAFETY: a standard initialiser with valid arguments.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main_thread),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: `Retained` releases the window, so AppKit must not.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));

        let delegate = Delegate::alloc(main_thread).set_ivars(Cell::new(false));
        // SAFETY: the plain initialiser of `NSObject`.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

        let container = NSView::initWithFrame(NSView::alloc(main_thread), frame);
        // Keeps the container at the top while the window changes its height.
        container.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
        if let Some(content) = window.contentView() {
            content.addSubview(&container);
        }

        let this = Self {
            window,
            container,
            delegate,
        };
        this.window.center();
        this.show();
        this
    }

    /// Brings the window to the front, even if another app is active, and takes
    /// the keyboard, if that app lets it go.
    pub fn show(&self) {
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
        NSApplication::sharedApplication(self.window.mtm()).activate();
    }

    /// Whether `window` belongs to an `EditorWindow`.
    pub fn owns(window: &NSWindow) -> bool {
        let delegate = window.delegate();
        delegate.is_some_and(|delegate| delegate.isKindOfClass(Delegate::class()))
    }

    pub fn center(&self) {
        self.window.center();
    }

    pub fn make_resizable(&self) {
        let style = self.window.styleMask() | NSWindowStyleMask::Resizable;
        self.window.setStyleMask(style);
    }

    /// The `NSView *` for the plugin. Valid while the window lives.
    pub fn container(&self) -> *mut c_void {
        Retained::as_ptr(&self.container).cast_mut().cast()
    }

    /// The size of the area below the title bar.
    pub fn size(&self) -> Size {
        let content = self.window.contentRectForFrameRect(self.window.frame());
        content.size.into()
    }

    /// Resizes the window and the container. The top left corner stays in place.
    pub fn resize(&self, size: Size) {
        let old = self.window.frame();
        let content = NSRect::new(old.origin, size.into());
        let mut frame = self.window.frameRectForContentRect(content);
        frame.origin = old.origin;
        frame.origin.y += old.size.height - frame.size.height;
        self.window.setFrame_display(frame, true);
        self.resize_container(size);
    }

    /// Resizes the container only.
    pub fn resize_container(&self, size: Size) {
        // AppKit's y axis points up.
        let y = self.size().height - size.height;
        let origin = NSPoint::new(0.0, y.into());
        self.container.setFrame(NSRect::new(origin, size.into()));
    }

    /// Whether the user is dragging the window's edge.
    pub fn is_being_resized(&self) -> bool {
        self.window.inLiveResize()
    }

    /// Whether the user clicked the close button.
    pub fn close_requested(&self) -> bool {
        self.delegate.ivars().get()
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        self.window.close();
    }
}
