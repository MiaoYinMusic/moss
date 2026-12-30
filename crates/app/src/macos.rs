//! What Moss needs from macOS and GPUI does not offer.

use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use gpui::{App, CursorStyle, Hsla, Rgba, Task, Window};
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

/// An `NSPoint`.
#[repr(C)]
struct Place {
    x: f64,
    y: f64,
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

/// Gives the title bar the colour of what is below it, and white text. GPUI can
/// only make it disappear.
pub fn colour_title_bar(window: &Window, color: Hsla) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let Rgba { r, g, b, .. } = color.into();
    let [r, g, b] = [r, g, b].map(f64::from);
    let selector = |name: &std::ffi::CStr| {
        // SAFETY: the name ends with a zero.
        unsafe { sel_registerName(name.as_ptr()) }
    };
    // SAFETY: the view is alive, as the borrowed window owns it, and this is the main
    // thread, where GPUI keeps its windows. The methods have the signatures that the
    // names of the functions say. The window keeps the two objects that it is given.
    unsafe {
        let native = send(handle.ns_view.as_ptr(), selector(c"window"));
        if native.is_null() {
            return;
        }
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
    extern "C" fn ignore(_: *const Block, _: i8) {}
    #[repr(C)]
    struct Block {
        class: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: extern "C" fn(*const Block, i8),
        descriptor: &'static Descriptor,
    }
    #[repr(C)]
    struct Descriptor {
        reserved: usize,
        size: usize,
    }
    // SAFETY: immutable, and the pointer is the address of a class.
    unsafe impl Sync for Block {}
    const IS_GLOBAL: i32 = 1 << 28;
    static DESCRIPTOR: Descriptor = Descriptor {
        reserved: 0,
        size: size_of::<Block>(),
    };
    static IGNORE: Block = Block {
        class: &raw const _NSConcreteGlobalBlock,
        flags: IS_GLOBAL,
        reserved: 0,
        invoke: ignore,
        descriptor: &DESCRIPTOR,
    };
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
        let style = match crate::application::title_bar(String::new()).appears_transparent {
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
