//! Only read the system registry here. Even a parameter query belongs in a child.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{
    Once,
    atomic::{AtomicU64, Ordering},
};

use objc2_audio_toolbox::*;
use objc2_core_foundation::{
    CFDictionary, CFNotificationCenter, CFNotificationSuspensionBehavior, CFRetained, CFString,
};

use crate::{HostError, PluginId, PluginInfo};

pub const INSTRUMENT: u32 = u32::from_be_bytes(*b"aumu");
pub const MUSIC_EFFECT: u32 = u32::from_be_bytes(*b"aumf");
const EFFECT: u32 = u32::from_be_bytes(*b"aufx");
const TYPES: [u32; 3] = [INSTRUMENT, EFFECT, MUSIC_EFFECT];

static REVISION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn revision() -> u64 {
    unsafe extern "C-unwind" fn changed(
        _: *mut CFNotificationCenter,
        _: *mut c_void,
        _: *const CFString,
        _: *const c_void,
        _: *const CFDictionary,
    ) {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
    static WATCH: Once = Once::new();
    WATCH.call_once(|| {
        if let Some(center) = CFNotificationCenter::local_center() {
            // SAFETY: the observer and callback live for the process, on any thread.
            unsafe {
                center.add_observer(
                    ptr::from_ref(&REVISION).cast(),
                    Some(changed),
                    Some(kAudioComponentRegistrationsChangedNotification),
                    ptr::null(),
                    CFNotificationSuspensionBehavior::DeliverImmediately,
                )
            };
        }
    });
    REVISION.load(Ordering::Relaxed)
}

fn class(desc: &AudioComponentDescription) -> [u8; 16] {
    [
        desc.componentType,
        desc.componentSubType,
        desc.componentManufacturer,
        0,
    ]
    .map(u32::to_be_bytes)
    .as_flattened()
    .try_into()
    .expect("four four-byte codes")
}

fn registrations(
    mut query: AudioComponentDescription,
) -> impl Iterator<Item = (AudioComponent, AudioComponentDescription)> {
    let mut current = ptr::null_mut();
    std::iter::from_fn(move || {
        loop {
            // SAFETY: null or the preceding registry entry, with a live query.
            current = unsafe { AudioComponentFindNext(current, NonNull::from(&mut query)) };
            if current.is_null() {
                return None;
            }
            let mut desc = query;
            // SAFETY: current was just returned and desc is writable.
            if unsafe { AudioComponentGetDescription(current, NonNull::from(&mut desc)) } == 0
                && desc.componentType == query.componentType
                && desc.componentSubType != 0
                && desc.componentManufacturer != 0
            {
                return Some((current, desc));
            }
        }
    })
    .fuse()
}

/// Instruments and effects registered for this process. No instances are created.
pub fn audio_units() -> Vec<PluginInfo> {
    let mut found = Vec::new();
    for kind in TYPES {
        let query = AudioComponentDescription {
            componentType: kind,
            componentSubType: 0,
            componentManufacturer: 0,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        for (component, desc) in registrations(query) {
            let mut name = ptr::null();
            let mut version = 0;
            // SAFETY: metadata only, both outputs writable. CopyName transfers +1.
            let name = unsafe {
                if AudioComponentCopyName(component, NonNull::from(&mut name)) != 0 {
                    continue;
                }
                AudioComponentGetVersion(component, NonNull::from(&mut version));
                let Some(name) = NonNull::new(name.cast_mut()) else {
                    continue;
                };
                CFRetained::from_raw(name).to_string()
            };
            let (vendor, title) = name.split_once(':').unwrap_or(("Unknown", &name));
            let id = class(&desc);
            found.push(PluginInfo {
                path: format!("au:{:032x}", u128::from_be_bytes(id)).into(),
                id: PluginId::audio_unit(id),
                clap_id: String::new(),
                name: title.trim().to_owned(),
                vendor: vendor.trim().to_owned(),
                version: format!(
                    "{}.{}.{}",
                    version >> 16,
                    (version >> 8) & 255,
                    version & 255
                ),
                categories: if kind == INSTRUMENT {
                    "Instrument|Audio Units"
                } else {
                    "Fx|Audio Units"
                }
                .into(),
            });
        }
    }
    found
}

pub(super) fn find(id: [u8; 16]) -> Result<(AudioComponent, AudioComponentDescription), HostError> {
    let [kind, sub, manufacturer, pad] = id
        .as_chunks::<4>()
        .0
        .as_array::<4>()
        .copied()
        .expect("16 bytes")
        .map(u32::from_be_bytes);
    let missing = || {
        HostError::Load("Check that this Audio Unit is installed and available on this Mac.".into())
    };
    if !TYPES.contains(&kind) || sub == 0 || manufacturer == 0 || pad != 0 {
        return Err(missing());
    }
    let query = AudioComponentDescription {
        componentType: kind,
        componentSubType: sub,
        componentManufacturer: manufacturer,
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    registrations(query)
        .find(|(_, d)| class(d) == id)
        .ok_or_else(missing)
}

/// Child only. Scanning reads the manifest. The process that will use the
/// unit registers its factory before creating the instance.
pub(crate) struct BundleUnit {
    pub info: PluginInfo,
    desc: AudioComponentDescription,
    version: u32,
    name: String,
    symbol: String,
}

impl BundleUnit {
    pub(super) fn register(
        mut self,
    ) -> Result<(AudioComponent, AudioComponentDescription), HostError> {
        let bundle = crate::vst3::bundle::open_bundle(&self.info.path)?;
        let symbol = CFString::from_str(&self.symbol);
        let factory =
            NonNull::new(bundle.function_pointer_for_name(Some(&symbol))).ok_or_else(|| {
                HostError::Load("Export the factoryFunction named in Info.plist.".into())
            })?;
        // SAFETY: AudioComponents names an AudioComponentFactoryFunction. The
        // descriptor and name live through registration, the code until exit.
        let component = unsafe {
            AudioComponentRegister(
                NonNull::from(&mut self.desc),
                &CFString::from_str(&self.name),
                self.version,
                std::mem::transmute::<NonNull<c_void>, AudioComponentFactoryFunction>(factory),
            )
        };
        if component.is_null() {
            return Err(HostError::Load("AudioComponentRegister failed. Check the Audio Unit codes and access to AudioToolbox.".into()));
        }
        std::mem::forget(bundle);
        Ok((component, self.desc))
    }
}

pub(crate) fn bundle_units(path: &std::path::Path) -> Result<Vec<BundleUnit>, HostError> {
    use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSNumber, NSString, NSURL};
    let bad = || HostError::Load("Check AudioComponents and factoryFunction in Info.plist.".into());
    let list = NSURL::from_directory_path(path)
        .and_then(|url| NSBundle::bundleWithURL(&url))
        .and_then(|b| b.objectForInfoDictionaryKey(&NSString::from_str("AudioComponents")))
        .and_then(|a| a.downcast::<NSArray>().ok())
        .ok_or_else(|| {
            HostError::Load("Provide an AudioComponents array in Contents/Info.plist.".into())
        })?;
    if !(1..=16).contains(&list.len()) {
        return Err(bad());
    }

    let mut units = vec![];
    for item in list.iter() {
        let dict = item.downcast_ref::<NSDictionary>().ok_or_else(bad)?;
        let get = |key: &str| dict.objectForKey(&NSString::from_str(key)).ok_or_else(bad);
        let text = |key| {
            get(key)?
                .downcast_ref::<NSString>()
                .map(|v| v.to_string())
                .ok_or_else(bad)
        };
        let code = |key| {
            text(key)?
                .as_bytes()
                .try_into()
                .map(u32::from_be_bytes)
                .map_err(|_| bad())
        };
        let desc = AudioComponentDescription {
            componentType: code("type")?,
            componentSubType: code("subtype")?,
            componentManufacturer: code("manufacturer")?,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        if !TYPES.contains(&desc.componentType) {
            return Err(bad());
        }
        let name = text("name")?;
        let version = get("version")?
            .downcast_ref::<NSNumber>()
            .ok_or_else(bad)?
            .as_u32();
        let symbol = text("factoryFunction")?;
        let (vendor, title) = name.split_once(':').unwrap_or(("Unknown", &name));
        let info = PluginInfo {
            path: path.into(),
            id: PluginId::audio_unit(class(&desc)),
            clap_id: String::new(),
            name: title.trim().into(),
            vendor: vendor.trim().into(),
            version: format!(
                "{}.{}.{}",
                version >> 16,
                (version >> 8) & 255,
                version & 255
            ),
            categories: if desc.componentType == INSTRUMENT {
                "Instrument|Audio Units"
            } else {
                "Fx|Audio Units"
            }
            .into(),
        };
        units.push(BundleUnit {
            info,
            desc,
            version,
            name,
            symbol,
        });
    }
    Ok(units)
}
