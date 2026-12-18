//! Enumerate VST3 factory classes.

use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::sync::Arc;

use vst3::Steinberg::Vst::IHostApplication;
use vst3::Steinberg::{
    FUnknown, IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactory3,
    IPluginFactory3Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2, PClassInfoW, PFactoryInfo,
    kResultOk,
};
use vst3::{ComPtr, Interface};

use crate::HostError;
use crate::vst3::com::HostApplication;
use crate::vst3::strings::{from_chars, from_utf16};

/// Category of the classes that process audio. A C macro in the SDK, so the
/// bindings lack it.
const AUDIO_CLASS_CATEGORY: &str = "Audio Module Class";

/// Creates the objects of a loaded bundle. Main thread only.
///
/// Every plugin instance keeps a clone, which tells the module registry that
/// the bundle is in use.
#[derive(Clone)]
pub struct Factory {
    factory: ComPtr<IPluginFactory>,
    host: ComPtr<IHostApplication>,
    users: Arc<()>,
}

/// A plugin in a bundle.
pub struct AudioClass {
    pub id: [u8; 16],
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub categories: String,
}

impl Factory {
    pub fn new(factory: ComPtr<IPluginFactory>) -> Self {
        let this = Self {
            factory,
            host: HostApplication::create(),
            users: Arc::default(),
        };
        if let Some(factory) = this.factory.cast::<IPluginFactory3>() {
            // SAFETY: `host` is a live object that `this` keeps. The result only
            // says whether the plugin cares.
            unsafe { factory.setHostContext(this.host_context()) };
        }
        this
    }

    /// Whether a plugin instance holds a clone of this factory.
    pub fn is_in_use(&self) -> bool {
        Arc::strong_count(&self.users) > 1
    }

    /// The context for `IPluginBase::initialize`. Borrowed from this factory.
    pub fn host_context(&self) -> *mut FUnknown {
        self.host.as_ptr().cast()
    }

    pub fn create<I: Interface>(&self, class_id: &[u8; 16]) -> Result<ComPtr<I>, HostError> {
        let mut object: *mut c_void = ptr::null_mut();
        // SAFETY: despite their type, both ids are 16 raw bytes, not C strings.
        let result = unsafe {
            self.factory.createInstance(
                class_id.as_ptr().cast(),
                I::IID.as_ptr().cast(),
                &mut object,
            )
        };
        HostError::check("createInstance", result)?;
        // SAFETY: on success `object` is an `I`, already retained for us.
        unsafe { ComPtr::from_raw(object.cast()) }.ok_or(HostError::Unsupported("such class"))
    }

    pub fn audio_classes(&self) -> Vec<AudioClass> {
        // SAFETY: plain calls on a live factory, with a struct for the result.
        let (count, vendor) = unsafe {
            let mut info: PFactoryInfo = mem::zeroed();
            self.factory.getFactoryInfo(&mut info);
            (self.factory.countClasses(), from_chars(&info.vendor))
        };
        (0..count)
            .filter_map(|index| self.class(index))
            .filter(|(category, _)| category == AUDIO_CLASS_CATEGORY)
            .map(|(_, mut class)| {
                if class.vendor.is_empty() {
                    class.vendor.clone_from(&vendor);
                }
                class
            })
            .collect()
    }

    /// The category and description of class `index`, from the newest of the
    /// three struct versions that the plugin implements.
    fn class(&self, index: i32) -> Option<(String, AudioClass)> {
        if let Some(factory) = self.factory.cast::<IPluginFactory3>() {
            // SAFETY: all-zero is valid for this plain C struct, a local that the
            // plugin fills in.
            let info = unsafe {
                let mut info: PClassInfoW = mem::zeroed();
                let result = factory.getClassInfoUnicode(index, &mut info);
                (result == kResultOk).then_some(info)
            };
            if let Some(info) = info {
                let class = AudioClass {
                    id: info.cid.map(|c| c as u8),
                    name: from_utf16(&info.name),
                    vendor: from_utf16(&info.vendor),
                    version: from_utf16(&info.version),
                    categories: from_chars(&info.subCategories),
                };
                return Some((from_chars(&info.category), class));
            }
        }
        if let Some(factory) = self.factory.cast::<IPluginFactory2>() {
            // SAFETY: as above.
            let info = unsafe {
                let mut info: PClassInfo2 = mem::zeroed();
                let result = factory.getClassInfo2(index, &mut info);
                (result == kResultOk).then_some(info)
            };
            if let Some(info) = info {
                let class = AudioClass {
                    id: info.cid.map(|c| c as u8),
                    name: from_chars(&info.name),
                    vendor: from_chars(&info.vendor),
                    version: from_chars(&info.version),
                    categories: from_chars(&info.subCategories),
                };
                return Some((from_chars(&info.category), class));
            }
        }
        // SAFETY: as above.
        let info = unsafe {
            let mut info: PClassInfo = mem::zeroed();
            let result = self.factory.getClassInfo(index, &mut info);
            (result == kResultOk).then_some(info)
        }?;
        let class = AudioClass {
            id: info.cid.map(|c| c as u8),
            name: from_chars(&info.name),
            vendor: String::new(),
            version: String::new(),
            categories: String::new(),
        };
        Some((from_chars(&info.category), class))
    }
}
