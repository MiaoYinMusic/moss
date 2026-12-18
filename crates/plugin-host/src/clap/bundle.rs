//! Load CLAP bundles and enumerate classes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_core_foundation::{CFBundle, CFRetained, CFString};

use super::abi::*;
use crate::{HostError, PluginId, PluginInfo};

pub(super) struct Module {
    _bundle: CFRetained<CFBundle>,
    deinit: unsafe extern "C" fn(),
    pub factory: *const PluginFactory,
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: only initialized modules are kept, until the last instance is gone.
        unsafe { (self.deinit)() }
    }
}

thread_local! {
    // None reserves the path while init can run a nested event loop.
    static MODULES: RefCell<HashMap<PathBuf, Option<Rc<Module>>>> = RefCell::default();
}

pub(crate) fn shutdown() {
    drop(MODULES.take());
}

pub(super) fn load(path: &Path) -> Result<Rc<Module>, HostError> {
    MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
    if let Some(module) = MODULES.with_borrow(|m| m.get(path).cloned()) {
        return module.ok_or_else(|| HostError::Load("CLAP initialization in progress".into()));
    }
    MODULES.with_borrow_mut(|m| m.insert(path.into(), None));
    let module = open(path).map(Rc::new);
    MODULES.with_borrow_mut(|m| match &module {
        Ok(module) => m.insert(path.into(), Some(module.clone())),
        Err(_) => m.remove(path),
    });
    module
}

fn open(path: &Path) -> Result<Module, HostError> {
    let bundle = crate::vst3::bundle::open_bundle(path)?;
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| HostError::Load("invalid bundle path".into()))?;
    let symbol = bundle.data_pointer_for_name(Some(&CFString::from_static_str("clap_entry")));
    let missing = HostError::Unsupported("compatible CLAP entry");
    // SAFETY: clap_entry is a data symbol owned by the retained bundle.
    unsafe {
        let Some(entry) = symbol.cast::<PluginEntry>().as_ref() else {
            return Err(missing);
        };
        let (Some(init), Some(deinit), Some(factory)) =
            (entry.init, entry.deinit, entry.get_factory)
        else {
            return Err(missing);
        };
        if entry.version.major < 1 || !init(path.as_ptr()) {
            return Err(missing);
        }
        let module = Module {
            _bundle: bundle,
            deinit,
            factory: factory(PLUGIN_FACTORY.as_ptr()).cast(),
        };
        if module.factory.is_null() {
            return Err(HostError::Unsupported("CLAP factory"));
        }
        Ok(module)
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control)
}

// Descriptor strings belong to the factory. Bound the search even for optional fields.
fn string(ptr: *const c_char, limit: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the descriptor supplies a C string, read only through its terminator.
    unsafe {
        let n = libc::strnlen(ptr, limit + 1);
        if n > limit {
            return None;
        }
        std::str::from_utf8(std::slice::from_raw_parts(ptr.cast(), n))
            .ok()
            .map(str::to_owned)
    }
}

fn categories(features: &[String]) -> Option<String> {
    let has = |s: &str| features.iter().any(|f| f == s);
    let instrument = has("instrument");
    if !instrument && !has("audio-effect") && (has("note-effect") || has("note-detector")) {
        return None;
    }
    let mut words = vec![if instrument { "Instrument" } else { "Fx" }];
    for feature in features {
        let word = match feature.as_str() {
            "synthesizer" => "Synth",
            "sampler" => "Sampler",
            "drum" | "drum-machine" => "Drum",
            "equalizer" => "EQ",
            "reverb" => "Reverb",
            "delay" => "Delay",
            "compressor" | "limiter" | "gate" | "expander" | "transient-shaper" | "de-esser"
            | "dynamics" => "Dynamics",
            "chorus" | "flanger" | "phaser" | "tremolo" | "modulator" | "modulation" => {
                "Modulation"
            }
            "distortion" | "waveshaper" | "saturation" => "Distortion",
            "filter" => "Filter",
            "analyzer" => "Analyzer",
            "utility" | "mixing" | "restoration" => "Tools",
            "pitch-shifter" | "pitch-correction" => "Pitch Shift",
            "mastering" => "Mastering",
            "spatial" | "surround" => "Spatial",
            "multi-effects" => "Multi",
            _ => continue,
        };
        if !words.contains(&word) {
            words.push(word)
        }
    }
    Some(words.join("|"))
}

pub(crate) fn scan(path: &Path) -> Result<Vec<PluginInfo>, HostError> {
    let module = load(path)?;
    // SAFETY: the module owns this non-null factory and its descriptors.
    let factory = unsafe { &*module.factory };
    descriptors(factory, path)
}

fn descriptors(factory: &PluginFactory, path: &Path) -> Result<Vec<PluginInfo>, HostError> {
    let (Some(count), Some(get)) = (factory.get_plugin_count, factory.get_plugin_descriptor) else {
        return Err(HostError::Unsupported("CLAP descriptors"));
    };
    // SAFETY: factory lives through enumeration.
    let count = unsafe { count(factory) };
    if count > 65536 {
        return Err(HostError::Load("too many CLAP descriptors".into()));
    }
    let mut ids = HashSet::new();
    let mut plugins = Vec::new();
    let mut notes = false;
    for i in 0..count {
        // SAFETY: index within the factory's count.
        let Some(d) = (unsafe { get(factory, i).as_ref() }) else {
            continue;
        };
        let (Some(id), Some(name)) = (string(d.id, 1024), string(d.name, 4096)) else {
            continue;
        };
        if d.version.major < 1 || !valid_id(&id) || name.is_empty() {
            continue;
        }
        let mut features = Vec::new();
        if !d.features.is_null() {
            for j in 0..256 {
                // SAFETY: the feature list is null terminated.
                let feature = unsafe { *d.features.add(j) };
                if feature.is_null() {
                    break;
                }
                if let Some(s) = string(feature, 256) {
                    features.push(s)
                }
            }
        }
        let Some(categories) = categories(&features) else {
            notes = true;
            continue;
        };
        if ids.insert(id.clone()) {
            plugins.push(PluginInfo {
                path: path.into(),
                id: PluginId::clap(&id),
                clap_id: id,
                name,
                vendor: string(d.vendor, 4096).unwrap_or_default(),
                version: string(d.plugin_version, 4096).unwrap_or_default(),
                categories,
            });
        }
    }
    if notes && plugins.is_empty() {
        return Err(HostError::Load(
            "only note plug-ins found. Moss needs an instrument or audio effect".into(),
        ));
    }
    Ok(plugins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clap::fixture::FACTORY;

    #[test]
    fn factory_classes_keep_their_ids_and_categories() {
        let path = Path::new("Fixture.clap");
        let classes = descriptors(&FACTORY, path).unwrap();
        assert_eq!(classes.len(), 2);
        assert_eq!(classes[0].id, PluginId::clap("org.moss.gain"));
        assert_eq!(classes[0].categories, "Fx|Dynamics");
        assert_eq!(classes[1].categories, "Instrument|Synth");
        assert_eq!(classes[1].clap_id, "org.moss.synth");
        assert_eq!(classes[1].path, path);
    }

    #[test]
    fn ids_and_note_only_classes_are_filtered() {
        for s in ["", "x\ny", "\u{7f}", &"a".repeat(1025)] {
            assert!(!valid_id(s))
        }
        assert!(valid_id(&"a".repeat(1024)));
        assert!(string(c"\xff".as_ptr(), 1024).is_none());
        assert_eq!(categories(&["note-detector".into()]), None);
        assert_eq!(
            categories(&[
                "note-effect".into(),
                "audio-effect".into(),
                "equalizer".into()
            ])
            .as_deref(),
            Some("Fx|EQ")
        );
        extern "C" fn repeated(f: *const PluginFactory, _: u32) -> *const PluginDescriptor {
            // SAFETY: the fixture has a first descriptor.
            unsafe { FACTORY.get_plugin_descriptor.unwrap()(f, 0) }
        }
        let factory = PluginFactory {
            get_plugin_descriptor: Some(repeated),
            ..FACTORY
        };
        assert_eq!(descriptors(&factory, Path::new("a.clap")).unwrap().len(), 1);
    }
}
