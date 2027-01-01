//! Embed native Audio Unit editors.

use super::{
    instantiate::{GlobalBlock, wait},
    property::{GLOBAL, list, set},
};
use crate::{
    HostError,
    editor_window::{EditorWindow, Size},
    process::KeyQueue,
};
use objc2::{MainThreadMarker, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSAutoresizingMaskOptions as Mask, NSView, NSViewController};
use objc2_audio_toolbox::*;
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::{
    cell::Cell,
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};

/// Offered to every view, and taken for one without a size of its own. It must
/// not be empty: AppKit gives the VST3 plug-in in Steinberg's wrapper only a
/// third of a view that grows from nothing.
const FALLBACK_SIZE: Size = Size {
    width: 640,
    height: 480,
};

pub(super) struct Editor {
    pub window: EditorWindow,
    view: Retained<NSView>,
    controller: Option<Retained<NSViewController>>,
    _factory: Option<Retained<AnyObject>>,
    previous: Cell<Size>,
    preferred: Cell<Option<Size>>,
}

fn size(s: NSSize) -> Option<Size> {
    let size = Size::from(s);
    ((1..=16384).contains(&size.width) && (1..=16384).contains(&size.height)).then_some(size)
}

impl Editor {
    pub fn open(
        unit: AudioUnit,
        v3: bool,
        title: &str,
        main: MainThreadMarker,
        keys: &'static KeyQueue,
    ) -> Result<Self, HostError> {
        let (view, controller, factory) = if v3 {
            let controller = request(unit).ok_or(HostError::NoEditor)?;
            (controller.view(), Some(controller), None)
        } else {
            let (view, factory) = cocoa(unit).ok_or(HostError::NoEditor)?;
            (view, None, Some(factory))
        };
        let preferred = controller
            .as_ref()
            .and_then(|c| size(c.preferredContentSize()));
        let initial = preferred
            .or_else(|| size(view.frame().size))
            .unwrap_or(FALLBACK_SIZE);
        let window = EditorWindow::open(title, initial, main, keys, |_| false);
        if v3
            || view
                .autoresizingMask()
                .intersects(Mask::ViewWidthSizable | Mask::ViewHeightSizable)
        {
            window.make_resizable();
        }
        view.setFrame(NSRect::new(NSPoint::ZERO, initial.into()));
        // SAFETY: EditorWindow owns this NSView until the window is dropped.
        unsafe { (&*window.container().cast::<NSView>()).addSubview(&view) };
        Ok(Self {
            window,
            view,
            controller,
            _factory: factory,
            previous: Cell::new(initial),
            preferred: Cell::new(preferred),
        })
    }

    pub fn follow(&self) {
        let window = self.window.size();
        let preferred = self
            .controller
            .as_ref()
            .and_then(|c| size(c.preferredContentSize()));
        let requested = if self.preferred.replace(preferred) != preferred {
            preferred
        } else {
            size(self.view.frame().size)
        };
        if !self.window.is_being_resized()
            && let Some(requested) = requested
            && requested != self.previous.get()
        {
            // The container can shrink or stretch the view on the way. Some views
            // notice their final size only in setFrame:.
            self.window.resize(requested);
            self.view
                .setFrame(NSRect::new(NSPoint::ZERO, requested.into()));
        } else if window != self.previous.get() {
            self.window.resize_container(window);
            self.view.setFrameSize(window.into());
        }
        self.previous.set(self.window.size());
    }
}

fn cocoa(unit: AudioUnit) -> Option<(Retained<NSView>, Retained<AnyObject>)> {
    let fields = list::<*mut AnyObject>(unit, kAudioUnitProperty_CocoaUI, 128);
    // SAFETY: CocoaUI consists of a retained CFURL followed by retained
    // CFStrings, all toll-free bridged. Consume every reference, even on failure.
    let fields: Vec<_> = fields
        .into_iter()
        .map(|p| unsafe { Retained::from_raw(p) })
        .collect();
    let (url, classes) = fields.split_first()?;
    let bundle = NSBundle::bundleWithURL(url.as_ref()?.downcast_ref::<NSURL>()?)?;
    // SAFETY: only the selected unit's UI bundle is loaded inside its own child.
    if !unsafe { bundle.load() } {
        return None;
    }
    for name in classes.iter().flatten() {
        let Some(class) = bundle.classNamed(name.downcast_ref::<NSString>()?) else {
            continue;
        };
        // SAFETY: CocoaUI names classes implementing AUCocoaUIBase. The view
        // is autoreleased. msg_send retains it for the editor.
        unsafe {
            let factory: Retained<AnyObject> = msg_send![class, new];
            let view: Option<Retained<NSView>> =
                msg_send![&*factory,uiViewForAudioUnit:unit,withSize:NSSize::from(FALLBACK_SIZE)];
            if let Some(view) = view {
                return Some((view, factory));
            }
        }
    }
    None
}

static VIEW: AtomicPtr<NSViewController> = AtomicPtr::new(ptr::null_mut());
static READY: AtomicBool = AtomicBool::new(false);

extern "C" fn received(_: *const c_void, controller: *mut NSViewController) {
    VIEW.store(controller, Ordering::Relaxed);
    READY.store(true, Ordering::Release);
}

fn request(unit: AudioUnit) -> Option<Retained<NSViewController>> {
    static CALLBACK: GlobalBlock<extern "C" fn(*const c_void, *mut NSViewController)> =
        GlobalBlock::new(received);
    let ask = || {
        let block = ptr::from_ref(&CALLBACK);
        set(
            unit,
            kAudioUnitProperty_RequestViewController,
            GLOBAL,
            block,
        ) == 0
    };
    let controller = answer(ask, || wait(|| READY.load(Ordering::Acquire)))?;
    // SAFETY: RequestViewController follows the copy rule. Only this main
    // thread takes the returned reference, once, after the callback.
    unsafe { Retained::from_raw(controller) }
}

/// Asks once for each click. This process has one Audio Unit, so an answer that comes after
/// the wait is as good for the next click.
fn answer(
    ask: impl FnOnce() -> bool,
    wait: impl FnOnce() -> bool,
) -> Option<*mut NSViewController> {
    if !READY.load(Ordering::Acquire) && !(ask() && wait()) {
        return None;
    }
    READY.store(false, Ordering::Relaxed);
    Some(VIEW.swap(ptr::null_mut(), Ordering::Relaxed))
}

#[test]
fn a_window_whose_answer_is_lost_or_late_can_be_asked_for_again() {
    let controller = |n: usize| ptr::without_provenance_mut(n);
    let answers = |n: usize| {
        received(ptr::null(), controller(n));
        true
    };
    assert_eq!(answer(|| false, || panic!("nothing will come")), None);
    // The first answer is lost.
    assert_eq!(answer(|| true, || false), None);
    assert_eq!(answer(|| answers(1), || true), Some(controller(1)));
    // It comes after the wait.
    assert_eq!(answer(|| true, || false), None);
    answers(2);
    let late = answer(|| panic!("it is here already"), || unreachable!());
    assert_eq!(late, Some(controller(2)));
    // The plug-in has no window, or none yet.
    assert_eq!(answer(|| answers(0), || true), Some(ptr::null_mut()));
    assert_eq!(answer(|| answers(3), || true), Some(controller(3)));
}
