//! Build the same two plugins exercised by the in-process tests as a bundle.
#[allow(dead_code)]
#[path = "../src/clap/abi.rs"]
mod abi;
#[path = "../src/clap/fixture.rs"]
mod fixture;

use abi::*;
use std::ffi::{CStr, c_char, c_void};

extern "C" fn init(path: *const c_char) -> bool {
    !path.is_null()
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
