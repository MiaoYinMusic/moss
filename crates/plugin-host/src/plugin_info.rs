//! Describe plugin formats, identities and audio configurations.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use sha2::{Digest, Sha256};

/// What a plugin does with the signal it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginKind {
    /// Turns notes into audio.
    Instrument,
    /// Transforms audio.
    Effect,
}

/// How the plugin will be called. Blocks are never longer than
/// [`moss_audio_engine::MAX_BLOCK`].
#[derive(Clone, Copy, Debug)]
pub struct AudioConfig {
    pub sample_rate: f64,
    /// How many frames the sound card asks for at a time.
    pub buffer_frames: u32,
}

/// The standard that a plug-in follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Format {
    Vst3,
    AudioUnit,
    Clap,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vst3 => "VST3",
            Self::AudioUnit => "Audio Units",
            Self::Clap => "CLAP",
        }
    }
}

/// Identifies a plug-in across versions and machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginId {
    pub format: Format,
    /// Unique only within its format. Raw bytes, because the textual form of a
    /// VST3 id differs between platforms.
    pub class: [u8; 16],
}

impl PluginId {
    pub const fn vst3(class: [u8; 16]) -> Self {
        Self {
            format: Format::Vst3,
            class,
        }
    }

    pub const fn audio_unit(class: [u8; 16]) -> Self {
        Self {
            format: Format::AudioUnit,
            class,
        }
    }

    /// CLAP identifies a plug-in by a text of any length, such as
    /// `com.u-he.diva`. A project stores that text. Everything that needs a short
    /// name of it, such as automation, uses this hash, so it must never change.
    pub fn clap(id: &str) -> Self {
        let hash = Sha256::new().chain_update("clap\0").chain_update(id);
        Self {
            format: Format::Clap,
            class: *hash.finalize().first_chunk().expect("32 bytes"),
        }
    }
}

/// Short and unique, for menus and agents.
impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.format {
            Format::Vst3 => "",
            Format::AudioUnit => "au:",
            Format::Clap => "clap:",
        })?;
        write!(f, "{:032x}", u128::from_be_bytes(self.class))
    }
}

impl FromStr for PluginId {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (format, class) = match text.split_once(':') {
            None => (Format::Vst3, text),
            Some(("au", class)) => (Format::AudioUnit, class),
            Some(("clap", class)) => (Format::Clap, class),
            Some(_) => return Err(()),
        };
        let class = u128::from_str_radix(class, 16).map_err(|_| ())?;
        Ok(Self {
            format,
            class: class.to_be_bytes(),
        })
    }
}

impl From<[u8; 16]> for PluginId {
    fn from(class: [u8; 16]) -> Self {
        Self::vst3(class)
    }
}

/// One plugin in a bundle, as found by [`scan_bundle`](crate::scan_bundle).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    /// Audio Units of the system's registry have none, and `au:` with their class
    /// instead.
    pub path: PathBuf,
    pub id: PluginId,
    /// What [`PluginId::clap`] was made of. Empty for the other formats.
    pub clap_id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// VST3 subcategories, separated by `|`, such as `Instrument|Synth`. The other
    /// formats are translated to them.
    pub categories: String,
}

impl PluginInfo {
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

/// The opposite of `as_encoded_bytes`, for bytes that Moss wrote on this computer. A name that
/// is not text gets lost on Windows.
pub(crate) fn path_from(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes).into();
    #[cfg(windows)]
    return String::from_utf8_lossy(bytes).into_owned().into();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(categories: &str) -> PluginKind {
        PluginInfo {
            path: PathBuf::new(),
            id: PluginId::vst3([0; 16]),
            clap_id: String::new(),
            name: String::new(),
            vendor: String::new(),
            version: String::new(),
            categories: categories.into(),
        }
        .kind()
    }

    /// Projects have these bytes.
    #[test]
    fn the_hash_of_a_clap_id_never_changes() {
        let id = PluginId::clap("com.u-he.diva");
        assert_eq!(id.format, Format::Clap);
        assert_eq!(
            u128::from_be_bytes(id.class),
            0xbb2fff70_13a354d1_577e3fa6_0b01e15a
        );
        assert_ne!(id, PluginId::clap("com.u-he.diva "));
    }

    #[test]
    fn ids_are_written_and_read_back() {
        for id in [
            PluginId::vst3([0; 16]),
            PluginId::audio_unit([9; 16]),
            PluginId::clap("org.example.gain"),
        ] {
            assert_eq!(id.to_string().parse(), Ok(id));
        }
        for text in ["", "moss:3", "au:", "clap:org.example.gain"] {
            assert_eq!(text.parse::<PluginId>(), Err(()));
        }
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
