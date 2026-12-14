use std::path::PathBuf;

/// What a plugin does with the signal it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginKind {
    /// Turns notes into audio.
    Instrument,
    /// Transforms audio.
    Effect,
}

/// How the plugin will be called. Blocks are never longer than
/// [`moss_engine::MAX_BLOCK`].
#[derive(Clone, Copy, Debug)]
pub struct AudioConfig {
    pub sample_rate: f64,
    /// How many frames the sound card asks for at a time.
    pub buffer_frames: u32,
}

/// One plugin in a bundle, as found by [`scan_bundle`](crate::scan_bundle).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    pub path: PathBuf,
    /// Identifies the plugin across versions and machines. Raw bytes, because
    /// the textual form of a VST3 id differs between platforms.
    pub class_id: [u8; 16],
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// VST3 subcategories, separated by `|`, such as `Instrument|Synth`.
    pub categories: String,
}

/// A class id is unique only within its format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluginId {
    Vst3([u8; 16]),
    AudioUnit([u8; 16]),
}

impl From<[u8; 16]> for PluginId {
    fn from(id: [u8; 16]) -> Self {
        Self::Vst3(id)
    }
}

impl PluginInfo {
    /// Audio Units have no bundle path in the registry. The reserved URI
    /// also gives Settings a stable key and travels in the existing load message.
    pub fn id(&self) -> PluginId {
        if self.path.as_os_str().as_encoded_bytes().starts_with(b"au:") {
            PluginId::AudioUnit(self.class_id)
        } else {
            PluginId::Vst3(self.class_id)
        }
    }

    pub fn format_name(&self) -> &'static str {
        match self.id() {
            PluginId::AudioUnit(_) => "Audio Units",
            PluginId::Vst3(_) => "VST3",
        }
    }

    pub fn is_instrument(&self) -> bool {
        self.categories.split('|').any(|c| c == "Instrument")
    }

    pub fn kind(&self) -> PluginKind {
        if self.is_instrument() {
            PluginKind::Instrument
        } else {
            PluginKind::Effect
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(categories: &str) -> PluginKind {
        PluginInfo {
            path: PathBuf::new(),
            class_id: [0; 16],
            name: String::new(),
            vendor: String::new(),
            version: String::new(),
            categories: categories.into(),
        }
        .kind()
    }

    #[test]
    fn kind_comes_from_the_subcategories() {
        assert_eq!(kind_of("Instrument|Synth"), PluginKind::Instrument);
        assert_eq!(kind_of("Synth|Instrument"), PluginKind::Instrument);
        assert_eq!(kind_of("Fx|Reverb"), PluginKind::Effect);
        assert_eq!(kind_of("Fx|Instrumental"), PluginKind::Effect);
        assert_eq!(kind_of(""), PluginKind::Effect);
    }
}
