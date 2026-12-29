//! Build the same three plugins exercised by the in-process tests as a bundle.
#[allow(dead_code)]
#[path = "../src/clap/abi.rs"]
mod abi;
#[path = "../src/clap/fixture.rs"]
mod fixture;

// The same executable also exercises a path-only Audio Unit.
#[allow(dead_code)]
#[path = "../tests/audio_units/component.rs"]
mod component;

use abi::*;
use std::ffi::{CStr, c_char, c_void};

extern "C" fn init(path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: CLAP passes the terminated bundle path to entry.init.
    let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    let path = std::path::Path::new(path.as_ref());
    let mode = std::fs::read(path.join("fault")).unwrap_or_default();
    if mode == [5] {
        use std::io::Write;
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(&[b'x'; 256 * 1024]);
        let _ = stderr.write_all(b"\nscan\t stopped\n");
        return false;
    }
    fixture::FAULT.store(
        mode.first().copied().unwrap_or_default() as usize,
        std::sync::atomic::Ordering::Relaxed,
    );
    let load = std::fs::read_to_string(path.join("load")).unwrap_or_default();
    fixture::LOAD.store(
        load.trim().parse().unwrap_or_default(),
        std::sync::atomic::Ordering::Relaxed,
    );
    true
}
extern "C" fn deinit() {}
extern "C" fn factory(name: *const c_char) -> *const c_void {
    // SAFETY: CLAP supplies a terminated factory name.
    if unsafe { CStr::from_ptr(name) } == PLUGIN_FACTORY {
        std::ptr::from_ref(&fixture::FACTORY).cast()
    } else {
        std::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub static clap_entry: PluginEntry = PluginEntry {
    version: VERSION,
    init: Some(init),
    deinit: Some(deinit),
    get_factory: Some(factory),
};
