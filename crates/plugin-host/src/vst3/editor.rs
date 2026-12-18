//! A plugin's editor and its window. Main thread only.

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::{mem, ptr};

use objc2::MainThreadMarker;
use vst3::Steinberg::Vst::{IEditController, IEditControllerTrait, ViewType};
use vst3::Steinberg::{
    IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect, kInvalidArgument,
    kPlatformTypeNSView, kResultFalse, kResultOk, kResultTrue, tresult,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

use crate::HostError;
use crate::editor_window::{EditorWindow, Size};
use crate::vst3::com::interface;

/// For plugins that only know their size once they are attached.
const FALLBACK_SIZE: Size = Size {
    width: 640,
    height: 480,
};

/// Longest side of a view that is taken seriously. AppKit throws an exception,
/// which would end the process, for windows far beyond this.
const MAX_SIDE: i32 = 16_384;

/// An open editor. Dropping it detaches the plugin and closes the window.
pub struct Editor {
    view: Rc<ComPtr<IPlugView>>,
    frame: ComWrapper<PlugFrame>,
    window: Rc<EditorWindow>,
    resizable: bool,
}

impl Editor {
    pub fn open(
        controller: &ComPtr<IEditController>,
        title: &str,
        main_thread: MainThreadMarker,
        keys: &'static crate::process::KeyQueue,
    ) -> Result<Self, HostError> {
        // SAFETY: main thread; the view is returned retained.
        let view = unsafe { ComPtr::from_raw(controller.createView(ViewType::kEditor)) }
            .ok_or(HostError::NoEditor)?;
        // SAFETY: main thread; the argument is a constant C string.
        if unsafe { view.isPlatformTypeSupported(kPlatformTypeNSView) } != kResultTrue {
            return Err(HostError::NoEditor);
        }
        // The window comes first: with a hidden one, some plugins put it on the
        // screen themselves.
        let size = view_size(&view).unwrap_or(FALLBACK_SIZE);
        let view = Rc::new(view);
        let weak = Rc::downgrade(&view);
        let window = Rc::new(EditorWindow::open(
            title,
            size,
            main_thread,
            keys,
            move |key| weak.upgrade().is_some_and(|view| on_key_down(&view, key)),
        ));
        let frame = PlugFrame::new(&window);
        // SAFETY: main thread. `frame` and the container outlive the attachment,
        // see `drop`.
        let result = unsafe {
            view.setFrame(interface(&frame));
            view.attached(window.container(), kPlatformTypeNSView)
        };
        if let Err(error) = HostError::check("IPlugView::attached", result) {
            // SAFETY: main thread.
            unsafe { view.setFrame(ptr::null_mut()) };
            return Err(error);
        }
        // Some plugins already called `resizeView`, others just have a new size.
        if let Some(size) = view_size(&view) {
            frame.resize_window(&window, size);
        }
        window.center();
        // SAFETY: main thread.
        let resizable = unsafe { view.canResize() } == kResultTrue;
        if resizable {
            window.make_resizable();
        }
        Ok(Self {
            view,
            frame,
            window,
            resizable,
        })
    }

    /// Brings the window to the front.
    pub fn show(&self) {
        self.window.show();
    }

    /// Whether the user clicked the close button.
    pub fn close_requested(&self) -> bool {
        self.window.close_requested()
    }

    /// Lets the plugin follow when the user resized the window.
    pub fn follow_window(&self) {
        if self.resizable {
            self.frame.follow_window(&self.window, &self.view);
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        // SAFETY: main thread, and the view is attached. The window closes
        // afterwards, when the fields are dropped.
        unsafe {
            self.view.setFrame(ptr::null_mut());
            self.view.removed();
        }
    }
}

/// Give the VST view a chance at keys its native controls passed on.
fn on_key_down(view: &ComPtr<IPlugView>, key: &crate::KeyPress) -> bool {
    use objc2_app_kit::NSEventModifierFlags as Flags;
    use vst3::Steinberg::KeyModifier_::{kAlternateKey, kCommandKey, kControlKey, kShiftKey};
    use vst3::Steinberg::VirtualKeyCodes_::{KEY_ENTER, KEY_RETURN, KEY_SPACE};

    let code = match key.key_code {
        36 => KEY_RETURN,
        49 => KEY_SPACE,
        76 => KEY_ENTER,
        _ => 0,
    };
    let mut modifiers = 0;
    for (flag, modifier) in [
        (Flags::Shift, kShiftKey),
        (Flags::Option, kAlternateKey),
        (Flags::Command, kCommandKey),
        (Flags::Control, kControlKey),
    ] {
        if key.modifiers & flag.bits() as u32 != 0 {
            modifiers |= modifier;
        }
    }
    let character = key.characters.encode_utf16().next().unwrap_or(0);
    // SAFETY: main thread, live view and no pointers.
    unsafe { view.onKeyDown(character, code as i16, modifiers as i16) == kResultTrue }
}

/// Keeps the window and the plugin's view at the same size.
struct PlugFrame {
    /// Weak, because a plugin that forgets to release the frame would keep the
    /// window on the screen.
    window: Weak<EditorWindow>,
    /// The window size that the view last adapted to.
    followed: Cell<Size>,
    /// Set if the view only accepted a different size than the window has.
    correction: Cell<Option<Size>>,
    in_on_size: Cell<bool>,
}

impl PlugFrame {
    fn new(window: &Rc<EditorWindow>) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            window: Rc::downgrade(window),
            followed: Cell::new(window.size()),
            correction: Cell::new(None),
            in_on_size: Cell::new(false),
        })
    }

    fn resize_window(&self, window: &EditorWindow, size: Size) {
        window.resize(size);
        // Not `size`, since AppKit may limit the window to the screen.
        self.followed.set(window.size());
        self.correction.set(None);
    }

    fn follow_window(&self, window: &EditorWindow, view: &ComPtr<IPlugView>) {
        let size = window.size();
        if size != self.followed.get() {
            self.followed.set(size);
            let mut rect = to_rect(size);
            // SAFETY: main thread; the plugin may adjust `rect`, a local.
            unsafe { view.checkSizeConstraint(&mut rect) };
            // The user can make a window so flat that nothing is left to show.
            if let Some(accepted) = to_size(&rect) {
                window.resize_container(accepted);
                self.call_on_size(view.as_com_ref(), accepted);
                self.correction.set((accepted != size).then_some(accepted));
            }
        }
        // Correcting the window while the user drags it would fight the mouse.
        if !window.is_being_resized()
            && let Some(size) = self.correction.get()
        {
            self.resize_window(window, size);
        }
    }

    fn call_on_size(&self, view: ComRef<IPlugView>, size: Size) -> tresult {
        self.in_on_size.set(true);
        // SAFETY: main thread; the pointer is to a local.
        let result = unsafe { view.onSize(&mut to_rect(size)) };
        self.in_on_size.set(false);
        result
    }
}

impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, rect: *mut ViewRect) -> tresult {
        // A plugin can call this on any thread, but AppKit would crash.
        if MainThreadMarker::new().is_none() {
            return kResultFalse;
        }
        // SAFETY: the caller provides valid pointers or null.
        let (view, rect) = unsafe { (ComRef::from_raw(view), rect.as_ref()) };
        let (Some(view), Some(size)) = (view, rect.and_then(to_size)) else {
            return kInvalidArgument;
        };
        let Some(window) = self.window.upgrade() else {
            return kResultFalse;
        };
        if self.in_on_size.get() {
            // The plugin is reacting to a size that it was just given.
            return kResultFalse;
        }
        self.resize_window(&window, size);
        // The plugin waits for this call before it lays itself out.
        self.call_on_size(view, size)
    }
}

/// `None` if the plugin does not know yet.
fn view_size(view: &ComPtr<IPlugView>) -> Option<Size> {
    // SAFETY: main thread; all-zero is valid for this plain C struct, a local.
    unsafe {
        let mut rect: ViewRect = mem::zeroed();
        let result = view.getSize(&mut rect);
        to_size(&rect).filter(|_| result == kResultOk)
    }
}

fn to_rect(size: Size) -> ViewRect {
    ViewRect {
        left: 0,
        top: 0,
        right: size.width,
        bottom: size.height,
    }
}

/// `None` if the rectangle is empty or absurdly large.
fn to_size(rect: &ViewRect) -> Option<Size> {
    let size = Size {
        width: rect.right.saturating_sub(rect.left),
        height: rect.bottom.saturating_sub(rect.top),
    };
    let is_valid = |side| (1..=MAX_SIDE).contains(&side);
    (is_valid(size.width) && is_valid(size.height)).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_absurd_rectangles_have_no_size() {
        let size = Size {
            width: 3,
            height: 4,
        };
        let mut rect = to_rect(size);
        assert_eq!(to_size(&rect), Some(size));
        (rect.left, rect.right) = (10, 13);
        assert_eq!(to_size(&rect), Some(size));
        rect.right = 10;
        assert_eq!(to_size(&rect), None);
        for (left, right) in [(i32::MAX, i32::MIN), (0, i32::MAX), (i32::MIN, i32::MAX)] {
            (rect.left, rect.right) = (left, right);
            assert_eq!(to_size(&rect), None);
        }
    }
}
