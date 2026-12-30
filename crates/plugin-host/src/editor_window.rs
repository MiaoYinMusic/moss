//! The native window around a plugin editor. Knows nothing about VST3.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSEventModifierFlags,
    NSEventType, NSResponder, NSText, NSTextField, NSTextInputClient, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotFound, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString,
};

use crate::process::{KeyPress, KeyQueue};

const SPACE: u16 = 49;

struct Keys {
    queue: &'static KeyQueue,
    offer: Box<dyn Fn(&KeyPress) -> bool>,
    /// The last Space that Moss got no matter who used it. It can come back unused, from a web
    /// page only later.
    sent: RefCell<Option<Retained<NSEvent>>>,
}

define_class!(
    // SAFETY: NSWindow is subclassable. All dispatch stays on the main thread.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Keys]
    #[name = "MossPluginWindow"]
    struct PluginWindow;

    impl PluginWindow {
        // Native views get the event first. Only unused keys reach the window
        // through the responder chain.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.offer_key(event);
        }

        // AppKit looks for Command shortcuts before sending keyDown:.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            // SAFETY: forwards the same event to NSWindow.
            let handled: bool = unsafe { msg_send![super(self), performKeyEquivalent: event] };
            if handled {
                true
            } else if event.r#type() == NSEventType::KeyDown
                && event.modifierFlags().contains(NSEventModifierFlags::Command)
                && event.charactersIgnoringModifiers().is_some_and(|s| s.to_string().eq_ignore_ascii_case("s"))
            {
                self.offer_key(event);
                true
            } else {
                false
            }
        }

        // A view can swallow even the transport shortcut. Check focus before
        // dispatch because the key itself can change it.
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let space = event.r#type() == NSEventType::KeyDown && event.keyCode() == SPACE
                && !event.isARepeat() // isARepeat raises for other event types
                && !self.firstResponder().is_some_and(|responder| {
                    responder.isKindOfClass(NSText::class()) || responder.isKindOfClass(NSTextField::class())
                        || has_caret(&responder)
                })
                && !self.has_sent(event);
            if space {
                self.ivars().sent.replace(Some(event.retain()));
            }
            // SAFETY: forwards the original event to NSWindow exactly once.
            unsafe { let _: () = msg_send![super(self), sendEvent: event]; }
            if space {
                self.ivars().queue.push(&key_press(event));
            }
        }
    }
);

impl PluginWindow {
    fn offer_key(&self, event: &NSEvent) {
        // A held key must not start and stop playback again and again.
        if event.isARepeat() {
            (self.ivars().offer)(&key_press(event));
            return;
        }
        let key = key_press(event);
        // Space is forwarded once, after native dispatch, even if consumed. If somebody seemed
        // to type and it still comes back, it was not typed.
        if !(self.ivars().offer)(&key) && !self.has_sent(event) {
            self.ivars().queue.push(&key);
        }
    }

    fn has_sent(&self, event: &NSEvent) -> bool {
        let sent = self.ivars().sent.borrow();
        sent.as_ref()
            .is_some_and(|sent| std::ptr::eq(&**sent, event))
    }
}

/// Whether somebody types into a text box that the view draws itself.
fn has_caret(responder: &NSResponder) -> bool {
    let is_new = <dyn NSTextInputClient as objc2::ProtocolType>::protocol()
        .is_some_and(|protocol| responder.conformsToProtocol(protocol));
    if is_new {
        // SAFETY: it conforms to the protocol that has this method.
        let range: NSRange = unsafe { msg_send![responder, selectedRange] };
        return range.location != NSNotFound as usize;
    }
    // JUCE up to 7.0.2 adopts the older NSTextInput, and gives a range only for selected text.
    if !responder.respondsToSelector(objc2::sel!(firstRectForCharacterRange:)) {
        return false;
    }
    let none = NSRange::new(0, 0);
    // SAFETY: only NSTextInput has a method of this name.
    let place: NSRect = unsafe { msg_send![responder, firstRectForCharacterRange: none] };
    place != NSRect::ZERO
}

fn key_press(event: &NSEvent) -> KeyPress {
    KeyPress {
        key_code: event.keyCode(),
        characters: event
            .characters()
            .map_or_else(String::new, |s| s.to_string()),
        modifiers: (event.modifierFlags().bits() & 0xff0000) as u32,
    }
}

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

/// Integration tests attach a real view without ordering a window or taking
/// keyboard focus from the user.
fn stays_hidden() -> bool {
    std::env::var_os("MOSS_TEST_HIDDEN_EDITOR").is_some()
}

/// Brings the windows that a plugin has opened by itself to the front, with the
/// keyboard.
pub fn raise_foreign() {
    let Some(main_thread) = MainThreadMarker::new().filter(|_| !stays_hidden()) else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    for window in app.windows().iter() {
        if window.isVisible() && !EditorWindow::owns(&window) {
            window.orderFrontRegardless();
        }
    }
    app.activate();
}

/// A titled window with a view for the plugin. Dropping it closes it.
///
/// Main thread only, which the AppKit types enforce.
pub struct EditorWindow {
    window: Retained<PluginWindow>,
    /// The plugin's parent view. Separate from the window's content view, which
    /// AppKit resizes before the plugin has agreed.
    container: Retained<NSView>,
    /// `NSWindow` only holds a weak reference.
    delegate: Retained<Delegate>,
}

impl EditorWindow {
    /// Opens a window in the middle of the screen and makes it key.
    pub fn open(
        title: &str,
        size: Size,
        main_thread: MainThreadMarker,
        queue: &'static KeyQueue,
        offer: impl Fn(&KeyPress) -> bool + 'static,
    ) -> Self {
        let frame = NSRect::new(NSPoint::ZERO, size.into());
        let window = PluginWindow::alloc(main_thread).set_ivars(Keys {
            queue,
            offer: Box::new(offer),
            sent: RefCell::default(),
        });
        // SAFETY: NSWindow's designated initialiser with valid arguments.
        let window: Retained<PluginWindow> = unsafe {
            msg_send![super(window), initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                backing: NSBackingStoreType::Buffered, defer: false]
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
        if stays_hidden() {
            return;
        }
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
