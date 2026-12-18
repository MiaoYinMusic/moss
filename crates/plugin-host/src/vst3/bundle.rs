//! Loading VST3 bundles.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use objc2::MainThreadMarker;
use objc2_core_foundation::{CFBundle, CFError, CFRetained, CFString, CFURL};
use objc2_foundation::{
    NSBundle, NSBundleExecutableArchitectureARM64, NSBundleExecutableArchitectureX86_64, NSURL,
};
use vst3::ComPtr;
use vst3::Steinberg::IPluginFactory;

use crate::HostError;
use crate::vst3::factory::Factory;

const NATIVE_ARCHITECTURE: u32 = if cfg!(target_arch = "aarch64") {
    NSBundleExecutableArchitectureARM64
} else {
    NSBundleExecutableArchitectureX86_64
};

struct Module {
    bundle: CFRetained<CFBundle>,
    factory: Factory,
}

thread_local! {
    /// The modules loaded by the main thread; empty on every other thread.
    ///
    /// They stay until [`shutdown`]: `bundleEntry` may only run once, and a
    /// plugin's timers and Objective-C classes can outlive its last instance.
    static MODULES: RefCell<HashMap<PathBuf, Module>> = RefCell::default();
}

/// Whether the bundle has code, but none for this process. Only reads file
/// headers. Any thread.
pub fn is_for_another_architecture(path: &Path) -> bool {
    NSURL::from_directory_path(path)
        .and_then(|url| NSBundle::bundleWithURL(&url))
        .and_then(|bundle| bundle.executableArchitectures())
        .is_some_and(|found| !found.iter().any(|a| a.as_u32() == NATIVE_ARCHITECTURE))
}

/// Loads a bundle unless it is loaded already. Main thread only.
pub fn load(path: &Path) -> Result<Factory, HostError> {
    MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
    if let Some(factory) =
        MODULES.with_borrow(|modules| modules.get(path).map(|module| module.factory.clone()))
    {
        return Ok(factory);
    }
    // The registry is not borrowed here, because plugin initialisers may run an
    // event loop that leads back into this function.
    let module = Module::open(path)?;
    let factory = module.factory.clone();
    MODULES.with_borrow_mut(|modules| modules.insert(path.to_owned(), module));
    Ok(factory)
}

/// Lets every loaded bundle clean up. Call on the main thread when quitting,
/// after every plugin and processor is gone. A bundle that
/// is still in use is skipped, because its code would crash afterwards.
pub fn shutdown() {
    crate::clap::bundle::shutdown();
    let unused: Vec<Module> = MODULES.with_borrow_mut(|modules| {
        modules
            .extract_if(|_, module| !module.factory.is_in_use())
            .map(|(_, module)| module)
            .collect()
    });
    for Module { bundle, factory } in unused {
        drop(factory);
        exit(&bundle);
    }
    MODULES.with_borrow(|modules| {
        for path in modules.keys() {
            eprintln!("moss-host: {} is still in use at shutdown", path.display());
        }
    });
}

impl Module {
    fn open(path: &Path) -> Result<Self, HostError> {
        let failed = |why: &str| HostError::Load(why.into());
        let bundle = open_bundle(path)?;
        let entry = function(&bundle, "bundleEntry").ok_or_else(|| failed("no bundleEntry"))?;
        let get_factory =
            function(&bundle, "GetPluginFactory").ok_or_else(|| failed("no GetPluginFactory"))?;
        // SAFETY: the VST3 specification gives these two functions these types.
        let (entry, get_factory) = unsafe {
            (
                mem::transmute::<NonNull<c_void>, unsafe extern "C" fn(&CFBundle) -> bool>(entry),
                mem::transmute::<NonNull<c_void>, unsafe extern "system" fn() -> *mut IPluginFactory>(
                    get_factory,
                ),
            )
        };
        // SAFETY: `bundleEntry` comes before everything else and runs once,
        // because the registry keeps the module. The factory is returned
        // retained.
        let factory = unsafe {
            if !entry(&bundle) {
                return Err(failed("bundleEntry failed"));
            }
            ComPtr::from_raw(get_factory())
        };
        let Some(factory) = factory else {
            exit(&bundle);
            return Err(failed("it has no plugin factory"));
        };
        Ok(Self {
            bundle,
            factory: Factory::new(factory),
        })
    }
}

/// Undoes `bundleEntry`. The code stays mapped, see [`MODULES`].
fn exit(bundle: &CFBundle) {
    if let Some(exit) = function(bundle, "bundleExit") {
        // SAFETY: the VST3 specification gives the function this type, and no
        // object of the module is left.
        unsafe {
            let exit: unsafe extern "C" fn() -> bool = mem::transmute(exit);
            exit();
        }
    }
}

fn function(bundle: &CFBundle, name: &'static str) -> Option<NonNull<c_void>> {
    NonNull::new(bundle.function_pointer_for_name(Some(&CFString::from_static_str(name))))
}

pub(crate) fn open_bundle(path: &Path) -> Result<CFRetained<CFBundle>, HostError> {
    let failed = |why: &str| HostError::Load(why.into());
    let bundle = CFURL::from_directory_path(path)
        .and_then(|url| CFBundle::new(None, Some(&url)))
        .ok_or_else(|| failed("it is not a bundle"))?;

    let mut error: *mut CFError = ptr::null_mut();
    // SAFETY: `error` is a valid place for the result. Running the code in
    // the bundle is what the caller asked for.
    if !unsafe { bundle.load_executable_and_return_error(&mut error) } {
        // SAFETY: the error is returned retained, if at all.
        let error = NonNull::new(error).map(|error| unsafe { CFRetained::from_raw(error) });
        let reason = error.and_then(|error| error.description());
        return Err(HostError::Load(
            reason.map_or("unknown error".into(), |reason| reason.to_string()),
        ));
    }

    Ok(bundle)
}
