//! What Moss needs from macOS and GPUI does not offer.

use std::cell::Cell;
use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use gpui::{App, CursorStyle, Hsla, Pixels, Rgba, Size, Task, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::widgets::icons::Icon;

type Object = *const c_void;

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: Object;
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSApp: Object;
}

#[link(name = "objc")]
#[allow(clashing_extern_declarations, reason = "see objc_msgSend below")]
unsafe extern "C" {
    static _NSConcreteGlobalBlock: c_void;
    fn objc_getClass(name: *const c_char) -> Object;
    fn sel_registerName(name: *const c_char) -> Object;
    fn objc_retain(object: Object) -> Object;
    fn objc_release(object: Object);
    fn class_getClassMethod(class: Object, selector: Object) -> *mut c_void;
    fn method_setImplementation(
        method: *mut c_void,
        implementation: extern "C" fn(Object, Object) -> Object,
    ) -> Object;
    // This function has the signature of the method that it calls, so it needs one
    // name here for each signature that is used.
    #[link_name = "objc_msgSend"]
    fn send(receiver: Object, selector: Object) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_object(receiver: Object, selector: Object, argument: Object) -> Object;
    #[link_name = "objc_msgSend"]
    fn set_object(receiver: Object, selector: Object, argument: Object);
    #[link_name = "objc_msgSend"]
    fn send_text(receiver: Object, selector: Object, text: *const c_char) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_for_number(receiver: Object, selector: Object, argument: Object) -> isize;
    #[link_name = "objc_msgSend"]
    fn send_for_bits(receiver: Object, selector: Object) -> u64;
    #[link_name = "objc_msgSend"]
    fn send_for_key_code(receiver: Object, selector: Object) -> u16;
    #[link_name = "objc_msgSend"]
    fn send_two(receiver: Object, selector: Object, first: Object, second: Object);
    #[link_name = "objc_msgSend"]
    fn send_options(receiver: Object, selector: Object, options: u64, reason: Object) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_bool(receiver: Object, selector: Object, argument: bool);
    #[link_name = "objc_msgSend"]
    fn send_for_bool(receiver: Object, selector: Object) -> bool;
    #[link_name = "objc_msgSend"]
    fn send_rgba(receiver: Object, selector: Object, r: f64, g: f64, b: f64, a: f64) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_bytes(receiver: Object, selector: Object, bytes: *const u8, length: usize) -> Object;
    #[link_name = "objc_msgSend"]
    fn trash_url(
        receiver: Object,
        selector: Object,
        url: Object,
        result: *mut Object,
        error: *mut Object,
    ) -> i8;
    #[link_name = "objc_msgSend"]
    fn send_at(receiver: Object, selector: Object, argument: Object, at: Place) -> Object;
    #[link_name = "objc_msgSend"]
    fn set_place(receiver: Object, selector: Object, place: Place);
    // Only on Apple silicon does it return a rectangle like any other value, and Moss needs that.
    #[link_name = "objc_msgSend"]
    fn send_for_frame(receiver: Object, selector: Object) -> Frame;
}

/// Whether [`trash`] can move it there. Almost every disk of a Mac has a Trash. For one without,
/// macOS says so when it refuses.
pub(crate) fn can_trash(_path: &std::path::Path) -> bool {
    true
}

/// An agent reads the error, too, so it is in English.
pub(crate) fn trash(path: &std::path::Path) -> Result<(), String> {
    let path =
        std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: the path is terminated. Foundation objects are borrowed for this
    // call on the main thread. The first output pointer may be null. The second one gets an
    // error only after a refusal, and its text lives as long as that.
    unsafe {
        let manager = send(
            objc_getClass(c"NSFileManager".as_ptr()),
            sel_registerName(c"defaultManager".as_ptr()),
        );
        let url = send_object(
            objc_getClass(c"NSURL".as_ptr()),
            sel_registerName(c"fileURLWithPath:".as_ptr()),
            string(path.as_ptr()),
        );
        let mut error = ptr::null();
        if trash_url(
            manager,
            sel_registerName(c"trashItemAtURL:resultingItemURL:error:".as_ptr()),
            url,
            ptr::null_mut(),
            &raw mut error,
        ) == 0
        {
            let why = send(error, sel_registerName(c"localizedDescription".as_ptr()));
            let why = send(why, sel_registerName(c"UTF8String".as_ptr()));
            if why.is_null() {
                return Err(n!("Check permissions to move this to the Trash.").0.into());
            }
            let why = std::ffi::CStr::from_ptr(why.cast());
            return Err(why.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

/// An `NSPoint` or an `NSSize`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f64,
    y: f64,
}

/// An `NSRect`. Its place is the lower left corner.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    at: Place,
    size: Place,
}

// ---- blocks --------------------------------------------------------------------

/// One without captured variables, so it lives as long as the program.
#[repr(C)]
struct Block<Function> {
    class: *const c_void,
    flags: i32,
    reserved: i32,
    /// Gets the block itself first.
    invoke: Function,
    descriptor: &'static Descriptor,
}

#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
}

// SAFETY: immutable, and the pointer is the address of a class.
unsafe impl<Function: Sync> Sync for Block<Function> {}

impl<Function> Block<Function> {
    const fn new(invoke: Function) -> Self {
        const IS_GLOBAL: i32 = 1 << 28;
        static DESCRIPTOR: Descriptor = Descriptor {
            reserved: 0,
            size: size_of::<Block<extern "C" fn()>>(),
        };
        Self {
            class: &raw const _NSConcreteGlobalBlock,
            flags: IS_GLOBAL,
            reserved: 0,
            invoke,
            descriptor: &DESCRIPTOR,
        }
    }
}

// ---- keys ----------------------------------------------------------------------

const KEY_DOWN: u64 = 10;
const KEY_UP: u64 = 11;
const COMMAND: u64 = 1 << 20;

thread_local! {
    // A direct NSWindow dispatch need not update NSApplication.currentEvent.
    static FORWARDED_KEY_UP: Cell<Option<(Object, u16)>> = const { Cell::new(None) };
    static FIELD_OPENER: Cell<Option<(Object, u16)>> = const { Cell::new(None) };
}

/// GPUI's key events carry the translated key. AppKit still has its physical code.
pub fn physical_key_code(window: &Window, down: bool) -> Option<u16> {
    physical_key(window, down).map(|(_, code)| code)
}

fn physical_key(window: &Window, down: bool) -> Option<(Object, u16)> {
    let native = native_window(window)?;
    let kind = if down { KEY_DOWN } else { KEY_UP };
    // SAFETY: native_window returned a non-null window and currentEvent returns an NSEvent or nil.
    unsafe {
        let code = key_code_for_window(native, kind, || {
            send(NSApp, sel_registerName(c"currentEvent".as_ptr()))
        })?;
        Some((native, code))
    }
}

/// Use the physical key because AppKit can offer it to the input method before GPUI sees it.
pub(crate) fn consume_field_opener(window: &Window) {
    if let Some(key) = physical_key(window, true) {
        FIELD_OPENER.set(Some(key));
    }
}

/// # Safety
/// `window` must be non-null, `kind` a key event type, and `current_event` must return a live
/// NSEvent or nil.
unsafe fn key_code_for_window(
    window: Object,
    kind: u64,
    current_event: impl FnOnce() -> Object,
) -> Option<u16> {
    if kind == KEY_UP
        && let Some((target, code)) = FORWARDED_KEY_UP.get()
        && target == window
    {
        return Some(code);
    }
    let event = current_event();
    // SAFETY: nil can receive both messages. Only a key event answers keyCode (unsigned short).
    unsafe {
        if send_for_bits(event, sel_registerName(c"type".as_ptr())) != kind
            || send(event, sel_registerName(c"window".as_ptr())) != window
        {
            return None;
        }
        Some(send_for_key_code(
            event,
            sel_registerName(c"keyCode".as_ptr()),
        ))
    }
}

/// Install once, before AppKit offers key events to the window or its input method.
pub fn install_key_monitor() {
    // SAFETY: +addLocalMonitorForEventsMatchingMask:handler: takes an NSEventMask and a block that
    // gets an NSEvent and returns one. AppKit keeps the monitor that it returns.
    unsafe {
        send_options(
            objc_getClass(c"NSEvent".as_ptr()),
            sel_registerName(c"addLocalMonitorForEventsMatchingMask:handler:".as_ptr()),
            (1 << KEY_DOWN) | (1 << KEY_UP),
            ptr::from_ref(&KEY_MONITOR).cast(),
        );
    }
}

static KEY_MONITOR: Block<extern "C" fn(Object, Object) -> Object> = Block::new(monitor_key);

/// AppKit goes on with the event that this returns.
extern "C" fn monitor_key(_: Object, event: Object) -> Object {
    // SAFETY: AppKit calls this on the main thread with an NSEvent, whose type and modifiers are
    // an NSUInteger each. Key events have an unsigned short key code and may have no window.
    unsafe {
        let kind = send_for_bits(event, sel_registerName(c"type".as_ptr()));
        if let Some((window, code)) = FIELD_OPENER.get()
            && send_for_key_code(event, sel_registerName(c"keyCode".as_ptr())) == code
        {
            if kind == KEY_DOWN && send_for_bool(event, sel_registerName(c"isARepeat".as_ptr())) {
                if send(event, sel_registerName(c"window".as_ptr())) == window {
                    return ptr::null();
                }
            } else {
                FIELD_OPENER.set(None);
            }
        }
        // AppKit can keep a key-up under Command from the window. Musical Typing needs it.
        if kind == KEY_UP
            && send_for_bits(event, sel_registerName(c"modifierFlags".as_ptr())) & COMMAND != 0
        {
            let window = send(event, sel_registerName(c"window".as_ptr()));
            if !window.is_null() {
                let code = send_for_key_code(event, sel_registerName(c"keyCode".as_ptr()));
                let previous = FORWARDED_KEY_UP.replace(Some((window, code)));
                set_object(window, sel_registerName(c"sendEvent:".as_ptr()), event);
                FORWARDED_KEY_UP.set(previous);
            }
        }
    }
    event
}

// ---- windows -------------------------------------------------------------------

/// Says in which menu macOS lists the open windows. GPUI does so for the menu "Window", which it
/// does not find in another language.
pub fn list_windows_in(title: &str) {
    // SAFETY: this is the main thread, where GPUI has just set the menus. Without them, or in a
    // hidden Moss without an `NSApp`, all these objects are nil, and nil answers with nil.
    unsafe {
        let bar = send(NSApp, sel_registerName(c"mainMenu".as_ptr()));
        let menu = submenu(bar, title);
        if !menu.is_null() {
            set_object(NSApp, sel_registerName(c"setWindowsMenu:".as_ptr()), menu);
        }
    }
}

/// # Safety
/// `menu` must be an `NSMenu` or nil. What is returned belongs to it.
unsafe fn submenu(menu: Object, title: &str) -> Object {
    let Ok(title) = std::ffi::CString::new(title) else {
        return ptr::null();
    };
    // SAFETY: see above. The methods have the signatures that the names of the functions say.
    unsafe {
        let selector = sel_registerName(c"itemWithTitle:".as_ptr());
        let item = send_object(menu, selector, string(title.as_ptr()));
        send(item, sel_registerName(c"submenu".as_ptr()))
    }
}

/// The `NSWindow`, which a hidden Moss does not have.
fn native_window(window: &Window) -> Option<Object> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: the view is alive, as the borrowed window owns it, and this is the main thread,
    // where GPUI keeps its windows. The method takes nothing and returns an object.
    let native = unsafe {
        send(
            handle.ns_view.as_ptr(),
            sel_registerName(c"window".as_ptr()),
        )
    };
    (!native.is_null()).then_some(native)
}

/// Says how small a window may become, which GPUI only does when it opens it. One that `has_grown`
/// also comes back onto its screen.
pub fn settle_window(window: &Window, least: Size<Pixels>, has_grown: bool, cx: &App) {
    let Some(native) = native_window(window) else {
        return;
    };
    let least = Place {
        x: least.width.into(),
        y: least.height.into(),
    };
    // SAFETY: the window is alive. The task releases it.
    let native = unsafe { objc_retain(native) } as usize;
    // GPUI changes the size in such a task, too, and this one comes after it. A window that moves
    // tells GPUI at once, which is busy until then.
    let task = async move {
        let native = native as Object;
        // SAFETY: the executor of GPUI for the foreground runs this on the main thread, and the
        // window is retained. The methods have the signatures that the names of the functions say.
        unsafe {
            let selector = |name: &std::ffi::CStr| sel_registerName(name.as_ptr());
            set_place(native, selector(c"setContentMinSize:"), least);
            let screen = send(native, selector(c"screen"));
            if has_grown && !screen.is_null() {
                let frame = send_for_frame(native, selector(c"frame"));
                let visible = send_for_frame(screen, selector(c"visibleFrame"));
                set_place(native, selector(c"setFrameOrigin:"), inside(frame, visible));
            }
            objc_release(native);
        }
    };
    cx.foreground_executor().spawn(task).detach();
}

/// Where a window lies inside of its screen. If it is too large for that, its title bar does.
fn inside(window: Frame, screen: Frame) -> Place {
    let within = |at: f64, size: f64, from: f64, length: f64| at.min(from + length - size);
    Place {
        x: within(window.at.x, window.size.x, screen.at.x, screen.size.x).max(screen.at.x),
        y: within(
            window.at.y.max(screen.at.y),
            window.size.y,
            screen.at.y,
            screen.size.y,
        ),
    }
}

/// Gives the title bar the colour of what is below it, and white text. GPUI can
/// only make it disappear.
pub fn colour_title_bar(window: &Window, color: Hsla) {
    let Some(native) = native_window(window) else {
        return;
    };
    let Rgba { r, g, b, .. } = color.into();
    let [r, g, b] = [r, g, b].map(f64::from);
    let selector = |name: &std::ffi::CStr| {
        // SAFETY: the name ends with a zero.
        unsafe { sel_registerName(name.as_ptr()) }
    };
    // SAFETY: see `native_window`. The methods have the signatures that the names of the
    // functions say. The window keeps the two objects that it is given.
    unsafe {
        let color = send_rgba(
            objc_getClass(c"NSColor".as_ptr()),
            selector(c"colorWithSRGBRed:green:blue:alpha:"),
            r,
            g,
            b,
            1.0,
        );
        let dark = send_object(
            objc_getClass(c"NSAppearance".as_ptr()),
            selector(c"appearanceNamed:"),
            string(c"NSAppearanceNameDarkAqua".as_ptr()),
        );
        set_object(native, selector(c"setAppearance:"), dark);
        set_object(native, selector(c"setBackgroundColor:"), color);
        send_bool(native, selector(c"setTitlebarAppearsTransparent:"), true);
    }
}

/// System Settings > Accessibility > Motion > Reduce motion.
pub fn reduces_motion() -> bool {
    // SAFETY: neither method takes anything. The first returns an object that lives on, the
    // second a BOOL.
    unsafe {
        let workspace = send(
            objc_getClass(c"NSWorkspace".as_ptr()),
            sel_registerName(c"sharedWorkspace".as_ptr()),
        );
        let selector = sel_registerName(c"accessibilityDisplayShouldReduceMotion".as_ptr());
        send_for_bool(workspace, selector)
    }
}

// ---- the pointer that loops -----------------------------------------------------

/// Says that dragging from here loops a region, after [`draw_loop_pointer`]. GPUI only knows
/// the pointers that macOS has, and none of them says that. Moss has no text that runs from
/// top to bottom, so the pointer for that is free.
pub const LOOP_POINTER: CursorStyle = CursorStyle::IBeamCursorForVerticalLayout;

/// Gives [`LOOP_POINTER`] its picture, in this program only.
pub fn draw_loop_pointer() {
    static POINTER: OnceLock<usize> = OnceLock::new();
    extern "C" fn pointer(_: Object, _: Object) -> Object {
        POINTER.get().map_or(ptr::null(), |it| *it as Object)
    }
    POINTER.get_or_init(|| {
        let picture = Icon::Cycle.pointer();
        // SAFETY: the methods have the signatures that the names of the functions say. The
        // data copies the bytes. The pointer is retained and never released, so the method
        // that returns it, which has the signature of the one that it replaces, always has it.
        unsafe {
            let cursors = objc_getClass(c"NSCursor".as_ptr());
            let data = send_bytes(
                objc_getClass(c"NSData".as_ptr()),
                sel_registerName(c"dataWithBytes:length:".as_ptr()),
                picture.as_ptr(),
                picture.len(),
            );
            let alloc = sel_registerName(c"alloc".as_ptr());
            let image = send_object(
                send(objc_getClass(c"NSImage".as_ptr()), alloc),
                sel_registerName(c"initWithData:".as_ptr()),
                data,
            );
            let mine = if image.is_null() {
                // The hand that it was before.
                let hand = sel_registerName(c"pointingHandCursor".as_ptr());
                objc_retain(send(cursors, hand))
            } else {
                let init = sel_registerName(c"initWithImage:hotSpot:".as_ptr());
                let middle = Place { x: 12., y: 12. };
                let mine = send_at(send(cursors, alloc), init, image, middle);
                objc_release(image);
                mine
            };
            let replaced = sel_registerName(c"IBeamCursorForVerticalLayout".as_ptr());
            let method = class_getClassMethod(cursors, replaced);
            if !mine.is_null() && !method.is_null() {
                method_setImplementation(method, pointer);
            }
            mine as usize
        }
    });
}

// ---- microphone ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Unknown,
    Granted,
    Denied,
}

/// In English, as an agent reads it, too.
pub const MICROPHONE_DENIED: &str = n!(
    "Moss may not use the microphone. Allow it in System Settings > Privacy & Security > \
     Microphone, and try again."
)
.0;

/// Checking authorization never requests it or starts a capture session.
pub fn microphone() -> MicrophoneAccess {
    // SAFETY: +authorizationStatusForMediaType: takes one NSString and
    // returns AVAuthorizationStatus (NSInteger). AVFoundation owns the string.
    let status = unsafe {
        let class = objc_getClass(c"AVCaptureDevice".as_ptr());
        let selector = sel_registerName(c"authorizationStatusForMediaType:".as_ptr());
        send_for_number(class, selector, AVMediaTypeAudio)
    };
    match status {
        1 | 2 => MicrophoneAccess::Denied,
        3 => MicrophoneAccess::Granted,
        _ => MicrophoneAccess::Unknown,
    }
}

/// Whether macOS has to be asked before the input is opened. It ends programs
/// that ask without saying what for, and only Moss.app says it. Started from a
/// terminal, Moss has the permissions of the terminal.
pub fn must_ask_for_microphone() -> bool {
    microphone() == MicrophoneAccess::Unknown && {
        // SAFETY: +mainBundle and -objectForInfoDictionaryKey: return objects that
        // belong to the bundle, which is never released. The key is an NSString.
        let usage = unsafe {
            let bundle = send(
                objc_getClass(c"NSBundle".as_ptr()),
                sel_registerName(c"mainBundle".as_ptr()),
            );
            let key = string(c"NSMicrophoneUsageDescription".as_ptr());
            let selector = sel_registerName(c"objectForInfoDictionaryKey:".as_ptr());
            send_object(bundle, selector, key)
        };
        !usage.is_null()
    }
}

/// Shows the question of macOS. The answer comes when the user gives it.
pub fn ask_for_microphone(cx: &App) -> Task<MicrophoneAccess> {
    // AVFoundation wants somebody to tell the answer to. It is read below instead,
    // so that nothing has to cross from its thread to this one.
    extern "C" fn ignore(_: Object, _: i8) {}
    static IGNORE: Block<extern "C" fn(Object, i8)> = Block::new(ignore);
    // SAFETY: +requestAccessForMediaType:completionHandler: takes an NSString and
    // a block that gets a BOOL. `IGNORE` has the layout of a block without captured
    // variables, and lives as long as the program.
    unsafe {
        send_two(
            objc_getClass(c"AVCaptureDevice".as_ptr()),
            sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr()),
            AVMediaTypeAudio,
            ptr::from_ref(&IGNORE).cast(),
        );
    }
    cx.spawn(async move |cx| {
        loop {
            let access = microphone();
            if access != MicrophoneAccess::Unknown {
                return access;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
    })
}

// ---- staying awake ---------------------------------------------------------------

/// While this exists, macOS does not slow Moss down when its window is covered.
/// Others who listen together would hear it, and renders would take forever.
pub struct Awake(Object);

impl Awake {
    pub fn new() -> Self {
        const USER_INITIATED_ALLOWING_IDLE_SYSTEM_SLEEP: u64 = 0x00EF_FFFF;
        const LATENCY_CRITICAL: u64 = 0xFF_0000_0000;
        // SAFETY: -beginActivityWithOptions:reason: takes a uint64_t and an
        // NSString, and returns an object that must be kept until the activity ends.
        unsafe {
            let selector = sel_registerName(c"beginActivityWithOptions:reason:".as_ptr());
            let options = USER_INITIATED_ALLOWING_IDLE_SYSTEM_SLEEP | LATENCY_CRITICAL;
            let reason = string(c"Playing, rendering or working together".as_ptr());
            Self(objc_retain(send_options(
                process_info(),
                selector,
                options,
                reason,
            )))
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the object is the one that beginning the activity returned, is
        // still retained, and is ended and released only here.
        unsafe {
            let selector = sel_registerName(c"endActivity:".as_ptr());
            send_object(process_info(), selector, self.0);
            objc_release(self.0);
        }
    }
}

/// # Safety
/// None beyond calling Objective-C: the object lives as long as the process.
unsafe fn process_info() -> Object {
    // SAFETY: +processInfo takes nothing and returns the shared object.
    unsafe {
        send(
            objc_getClass(c"NSProcessInfo".as_ptr()),
            sel_registerName(c"processInfo".as_ptr()),
        )
    }
}

/// # Safety
/// `text` must be UTF-8 that ends with a zero. The string belongs to the current
/// autorelease pool.
unsafe fn string(text: *const c_char) -> Object {
    // SAFETY: see above. +stringWithUTF8String: copies the text.
    unsafe {
        send_text(
            objc_getClass(c"NSString".as_ptr()),
            sel_registerName(c"stringWithUTF8String:".as_ptr()),
            text,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "objc")]
    #[allow(clashing_extern_declarations, reason = "see objc_msgSend above")]
    unsafe extern "C" {
        #[link_name = "objc_msgSend"]
        fn key_event(
            class: Object,
            selector: Object,
            kind: u64,
            at: Place,
            modifiers: u64,
            time: f64,
            window: isize,
            context: Object,
            text: Object,
            plain_text: Object,
            is_repeat: bool,
            key: u16,
        ) -> Object;
    }

    fn event(kind: u64, modifiers: u64, code: u16, is_repeat: bool) -> Object {
        let selector = c"keyEventWithType:location:modifierFlags:timestamp:windowNumber:\
            context:characters:charactersIgnoringModifiers:isARepeat:keyCode:";
        // SAFETY: the arguments match the selector, and this event has no window or context.
        let event = unsafe {
            key_event(
                objc_getClass(c"NSEvent".as_ptr()),
                sel_registerName(selector.as_ptr()),
                kind,
                Place { x: 0., y: 0. },
                modifiers,
                0.,
                0,
                ptr::null(),
                string(c"a".as_ptr()),
                string(c"a".as_ptr()),
                is_repeat,
                code,
            )
        };
        assert!(!event.is_null());
        event
    }

    #[test]
    fn the_key_that_opened_a_field_stops_before_appkit_text_input() {
        const OPENER: u16 = 15;
        const OTHER: u16 = 0;
        const SHIFT: u64 = 1 << 17;
        let repeat = event(KEY_DOWN, 0, OPENER, true);
        let shifted = event(KEY_DOWN, SHIFT, OPENER, true);
        let other_fresh = event(KEY_DOWN, 0, OTHER, false);
        let other_repeat = event(KEY_DOWN, 0, OTHER, true);
        let release = event(KEY_UP, 0, OPENER, false);
        let other_release = event(KEY_UP, 0, OTHER, false);
        let fresh = event(KEY_DOWN, 0, OPENER, false);
        let arm = || FIELD_OPENER.set(Some((ptr::null(), OPENER)));
        let monitor = |event| (KEY_MONITOR.invoke)(ptr::null(), event);
        arm();
        assert_eq!(monitor(shifted), ptr::null());
        assert_eq!(monitor(other_fresh), other_fresh);
        assert_eq!(monitor(other_repeat), other_repeat);
        assert_eq!(monitor(other_release), other_release);
        assert_eq!(monitor(repeat), ptr::null());
        assert_eq!(monitor(release), release);
        assert_eq!(monitor(repeat), repeat);

        arm();
        assert_eq!(monitor(fresh), fresh);
        assert_eq!(monitor(repeat), repeat);
    }

    /// Nothing is there, so nothing reaches the Trash of whoever runs this.
    #[test]
    fn the_trash_says_why_it_refuses() {
        let name = format!("moss-not-there-{}", std::process::id());
        let why = trash(&std::env::temp_dir().join(&name)).unwrap_err();
        assert!(why.contains(&name), "{why}");
    }

    /// Either answer is right, but without the method this would crash.
    #[test]
    fn the_system_says_whether_it_wants_less_motion() {
        assert_eq!(reduces_motion(), reduces_motion());
    }

    #[test]
    fn a_program_that_does_not_say_what_for_never_asks() {
        assert!(!must_ask_for_microphone());
    }

    /// The events are real ones, but they belong to no window, so another object is asked for
    /// what it has been sent. It is its own window.
    #[test]
    fn only_a_release_with_command_goes_straight_to_the_window() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        #[link(name = "objc")]
        #[allow(clashing_extern_declarations, reason = "see objc_msgSend above")]
        unsafe extern "C" {
            fn objc_allocateClassPair(parent: Object, name: *const c_char, extra: usize) -> Object;
            fn objc_registerClassPair(class: Object);
            fn class_addMethod(
                class: Object,
                selector: Object,
                method: *const c_void,
                types: *const c_char,
            ) -> bool;
        }
        static KIND: AtomicU64 = AtomicU64::new(0);
        static MODIFIERS: AtomicU64 = AtomicU64::new(0);
        static SENT: AtomicU64 = AtomicU64::new(0);
        static CODE: AtomicU64 = AtomicU64::new(u64::MAX);
        const KEY_CODE: u16 = 15;
        extern "C" fn kind(_: Object, _: Object) -> u64 {
            KIND.load(Relaxed)
        }
        extern "C" fn modifiers(_: Object, _: Object) -> u64 {
            MODIFIERS.load(Relaxed)
        }
        extern "C" fn window(this: Object, _: Object) -> Object {
            this
        }
        extern "C" fn key_code(_: Object, _: Object) -> u16 {
            KEY_CODE
        }
        extern "C" fn hear(this: Object, _: Object, event: Object) {
            SENT.fetch_add(u64::from(this == event), Relaxed);
            // SAFETY: the fake window is alive and there is no current AppKit event.
            let code = unsafe { key_code_for_window(this, KEY_UP, ptr::null) };
            CODE.store(code.map_or(u64::MAX, u64::from), Relaxed);
        }
        // SAFETY: the methods have the signatures that their names and types say. The new class
        // has another name in each run, and its object is never released.
        let fake = unsafe {
            let name = std::ffi::CString::new(format!("MossEvent{}", std::process::id())).unwrap();
            let parent = objc_getClass(c"NSObject".as_ptr());
            let class = objc_allocateClassPair(parent, name.as_ptr(), 0);
            for (name, method, types) in [
                (c"type", kind as *const c_void, c"Q@:"),
                (c"modifierFlags", modifiers as *const c_void, c"Q@:"),
                (c"window", window as *const c_void, c"@@:"),
                (c"keyCode", key_code as *const c_void, c"S@:"),
                (c"sendEvent:", hear as *const c_void, c"v@:@"),
            ] {
                let selector = sel_registerName(name.as_ptr());
                assert!(class_addMethod(class, selector, method, types.as_ptr()));
            }
            objc_registerClassPair(class);
            send(class, sel_registerName(c"new".as_ptr()))
        };
        const SHIFT: u64 = 1 << 17;
        for (kind, modifiers, is_sent) in [
            (KEY_UP, COMMAND, true),
            (KEY_UP, COMMAND | SHIFT, true),
            (KEY_UP, SHIFT, false),
            (KEY_UP, 0, false),
            (KEY_DOWN, COMMAND, false),
        ] {
            KIND.store(kind, Relaxed);
            MODIFIERS.store(modifiers, Relaxed);
            SENT.store(0, Relaxed);
            CODE.store(u64::MAX, Relaxed);
            // The block gives back what it got, also without a window.
            for event in [fake, event(kind, modifiers, 0, false)] {
                assert!(!event.is_null());
                assert_eq!((KEY_MONITOR.invoke)(ptr::null(), event), event);
            }
            assert_eq!(
                SENT.load(Relaxed),
                u64::from(is_sent),
                "{kind} {modifiers:#x}"
            );
            let expected = if is_sent {
                u64::from(KEY_CODE)
            } else {
                u64::MAX
            };
            assert_eq!(CODE.load(Relaxed), expected, "{kind} {modifiers:#x}");
            // SAFETY: the fake window is still alive and there is no current AppKit event.
            assert_eq!(
                unsafe { key_code_for_window(fake, KEY_UP, ptr::null) },
                None
            );
        }
    }

    /// GPUI asks macOS for it by this name.
    #[test]
    fn the_pointer_that_loops_has_its_own_picture() {
        draw_loop_pointer();
        draw_loop_pointer();
        // SAFETY: these methods take nothing and return objects that live on.
        unsafe {
            let get = |name: &std::ffi::CStr| {
                send(
                    objc_getClass(c"NSCursor".as_ptr()),
                    sel_registerName(name.as_ptr()),
                )
            };
            let mine = get(c"IBeamCursorForVerticalLayout");
            assert!(!mine.is_null());
            assert_eq!(mine, get(c"IBeamCursorForVerticalLayout"));
            assert_ne!(mine, get(c"pointingHandCursor"), "the picture can be read");
            assert!(!send(mine, sel_registerName(c"image".as_ptr())).is_null());
        }
    }

    #[test]
    fn the_menu_of_the_windows_is_found_in_every_language() {
        // SAFETY: the methods have the signatures that the names of the functions say. The two
        // new menus are never released.
        unsafe {
            let new = |class: &std::ffi::CStr| {
                let class = objc_getClass(class.as_ptr());
                send(class, sel_registerName(c"new".as_ptr()))
            };
            let [bar, item, windows] = [c"NSMenu", c"NSMenuItem", c"NSMenu"].map(new);
            let set = |name: &std::ffi::CStr, object, value| {
                set_object(object, sel_registerName(name.as_ptr()), value);
            };
            set(c"setTitle:", item, string(c"窗口".as_ptr()));
            set(c"setSubmenu:", item, windows);
            set(c"addItem:", bar, item);
            assert_eq!(submenu(bar, "窗口"), windows);
            assert!(submenu(bar, "Window").is_null());
            assert!(submenu(ptr::null(), "窗口").is_null());
        }
    }

    #[test]
    fn a_window_that_has_grown_comes_back_onto_its_screen() {
        let frame = |x: f64, y: f64, width: f64, height: f64| Frame {
            at: Place { x, y },
            size: Place {
                x: width,
                y: height,
            },
        };
        // A second screen, left of the first one, with a Dock below.
        let screen = frame(-1920., 70., 1920., 985.);
        for (window, (x, y)) in [
            (frame(-1500., 200., 700., 400.), (-1500., 200.)),
            (frame(-600., 800., 700., 400.), (-700., 655.)),
            (frame(-2000., 0., 700., 400.), (-1920., 70.)),
            (frame(-1000., 0., 2000., 1200.), (-1920., -145.)),
        ] {
            assert_eq!(inside(window, screen), Place { x, y });
        }
    }

    /// Otherwise it would be higher each time its project is opened. Only on Apple silicon does
    /// `objc_msgSend` return a rectangle like any other value.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn the_frame_of_a_project_window_is_its_content() {
        #[repr(C)]
        #[derive(Clone, Copy, Debug, PartialEq)]
        struct Rectangle {
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        }
        #[allow(clashing_extern_declarations, reason = "see objc_msgSend above")]
        unsafe extern "C" {
            #[link_name = "objc_msgSend"]
            fn send_rectangle(
                receiver: Object,
                selector: Object,
                rectangle: Rectangle,
                style: u64,
            ) -> Rectangle;
        }
        // As GPUI makes it: with a title, and buttons to close, minimize and resize it.
        const WINDOW: u64 = 0b1111;
        const FULL_SIZE_CONTENT: u64 = 1 << 15;
        let frame_around = |content, style| {
            // SAFETY: +frameRectForContentRect:styleMask: takes an NSRect and an NSUInteger, and
            // returns an NSRect. It only reckons.
            unsafe {
                let class = objc_getClass(c"NSWindow".as_ptr());
                let selector = sel_registerName(c"frameRectForContentRect:styleMask:".as_ptr());
                send_rectangle(class, selector, content, style)
            }
        };
        let content = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1200.0,
            height: 700.0,
        };
        let style = match crate::application::title_bar(String::new(), Default::default())
            .appears_transparent
        {
            true => WINDOW | FULL_SIZE_CONTENT,
            false => WINDOW,
        };
        assert_eq!(frame_around(content, style), content);
        assert!(frame_around(content, WINDOW).height > content.height);
    }

    #[test]
    fn an_activity_begins_and_ends() {
        drop(Awake::new());
        let (first, second) = (Awake::new(), Awake::new());
        assert!(!first.0.is_null() && !second.0.is_null());
        assert_ne!(first.0, second.0);
    }
}
