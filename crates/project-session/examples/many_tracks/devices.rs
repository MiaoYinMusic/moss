//! What is on the tracks: only devices that everybody has, so that numbers can be compared.

use std::fmt;
use std::str::FromStr;

use moss_audio_engine::AudioProcessor;
use moss_plugin_host::PluginInfo;
use moss_project_session::{Effect, Instrument, SAMPLE_RATE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Only strips, for what the mixer costs.
    Empty,
    /// Our own CLAP, so many one behind the other. Each computes for so many percent of the
    /// time, on a fast core with nothing else to do.
    Load { percent: f64, plugins: usize },
    /// An instrument and three effects that come with macOS.
    Apple,
    /// The same with those that come with Moss.
    Moss,
    /// More like a real song: Apple's and Moss's tracks by turns, chords that do not all begin
    /// together, and Apple's equalizer and compressor on the output.
    Song,
}

impl FromStr for Kind {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let load = |text: &str| {
            let (percent, plugins) = text.split_once('x').unwrap_or((text, "1"));
            let (percent, plugins) = (percent.parse().ok()?, plugins.parse().ok()?);
            (percent > 0.0 && (1..=9).contains(&plugins)).then_some(Self::Load { percent, plugins })
        };
        match text {
            "empty" => Ok(Self::Empty),
            "apple" => Ok(Self::Apple),
            "moss" => Ok(Self::Moss),
            "song" => Ok(Self::Song),
            _ => (text.strip_prefix("load:").and_then(load))
                .ok_or_else(|| format!("There is no kind “{text}”.")),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty"),
            Self::Load { percent, plugins } => {
                write!(f, "load:{percent}")?;
                match plugins {
                    1 => Ok(()),
                    _ => write!(f, "x{plugins}"),
                }
            }
            Self::Apple => f.write_str("apple"),
            Self::Moss => f.write_str("moss"),
            Self::Song => f.write_str("song"),
        }
    }
}

impl Kind {
    pub fn has_load(self) -> bool {
        matches!(self, Self::Load { .. })
    }

    /// Where in each beat the chords of a track begin, in sixteenths.
    pub fn sixteenth(self, track: usize) -> usize {
        match self {
            // Both kinds of tracks are at each place.
            Self::Song => track / 2 % 4,
            _ => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Part {
    Plugin(PluginInfo),
    Instrument(Instrument),
    Effect(Effect),
}

/// The devices of every track, found on this computer.
#[derive(Clone)]
pub struct Parts {
    pub kind: Kind,
    plugins: Vec<PluginInfo>,
}

impl Parts {
    pub fn find(kind: Kind, steps: usize) -> Result<Self, String> {
        let plugins = match kind {
            Kind::Empty | Kind::Moss => Vec::new(),
            Kind::Load { percent, .. } => plugins::with_load((steps as f64 * percent) as usize)?,
            Kind::Apple | Kind::Song => plugins::of_apple()?,
        };
        Ok(Self { kind, plugins })
    }

    pub fn plugins(&self) -> &[PluginInfo] {
        &self.plugins
    }

    /// What the track with this number has, the instrument first.
    pub fn of_track(&self, number: usize) -> Vec<Part> {
        let installed = |plugin: &PluginInfo| Part::Plugin(plugin.clone());
        match self.kind {
            Kind::Empty => Vec::new(),
            Kind::Load { plugins, .. } => {
                let effects = std::iter::repeat_n(&self.plugins[1], plugins - 1);
                [&self.plugins[0]]
                    .into_iter()
                    .chain(effects)
                    .map(installed)
                    .collect()
            }
            Kind::Apple => self.plugins.iter().map(installed).collect(),
            Kind::Song if number.is_multiple_of(2) => self.plugins.iter().map(installed).collect(),
            Kind::Moss | Kind::Song => vec![
                Part::Instrument(Instrument::Synth),
                Part::Effect(Effect::Eq),
                Part::Effect(Effect::Compressor),
                Part::Effect(Effect::Reverb),
            ],
        }
    }

    /// What everything goes through at the end.
    pub fn of_output(&self) -> &[PluginInfo] {
        match self.kind {
            Kind::Song => &self.plugins[1..3],
            _ => &[],
        }
    }
}

impl Part {
    /// Into this process, to see what it costs by itself.
    pub fn load(&self, buffer: u32) -> Result<Box<dyn AudioProcessor>, String> {
        match self {
            Self::Plugin(plugin) => plugins::load_here(plugin, buffer),
            Self::Instrument(kind) => {
                Ok(moss_instruments::create(*kind, SAMPLE_RATE, &[], Vec::new()).0)
            }
            Self::Effect(effect) => Ok(moss_effects::create(*effect, SAMPLE_RATE, &[]).0),
        }
    }
}

/// How many steps of our own CLAP take one percent of a fast core, for each frame.
pub fn steps_for_one_percent() -> Result<usize, String> {
    const STEPS: usize = 1000;
    let plugins = plugins::with_load(STEPS)?;
    let seconds = crate::cost::time_of_block(vec![plugins::load_here(&plugins[0], 256)?], 256);
    let of_a_step = seconds / 256.0 / STEPS as f64;
    Ok((0.01 / SAMPLE_RATE / of_a_step).round() as usize)
}

#[cfg(not(target_os = "macos"))]
mod plugins {
    use super::*;

    const NOT_HERE: &str = "Moss loads no plug-ins on this system yet.";

    pub fn with_load(_: usize) -> Result<Vec<PluginInfo>, String> {
        Err(NOT_HERE.into())
    }

    pub fn of_apple() -> Result<Vec<PluginInfo>, String> {
        Err(NOT_HERE.into())
    }

    pub fn load_here(_: &PluginInfo, _: u32) -> Result<Box<dyn AudioProcessor>, String> {
        Err(NOT_HERE.into())
    }
}

#[cfg(target_os = "macos")]
mod plugins {
    use std::time::Duration;
    use std::{env, fs, io};

    use moss_plugin_host::{AudioConfig, PluginId, audio_units, load_unprotected, scan_bundle};

    use super::*;
    use crate::song::folder;

    /// DLSMusicDevice, AUGraphicEQ, AUMultibandCompressor and AUMatrixReverb, as they are when
    /// they start: a piano, 31 bands, four bands, a medium hall.
    const APPLE: [&[u8; 12]; 4] = [
        b"aumudls appl",
        b"aufxgreqappl",
        b"aufxmcmpappl",
        b"aufxmrevappl",
    ];

    pub fn of_apple() -> Result<Vec<PluginInfo>, String> {
        let installed = audio_units();
        let find = |code: &[u8; 12]| {
            let mut class = [0; 16];
            class[..12].copy_from_slice(code);
            let id = PluginId::audio_unit(class);
            let found = installed.iter().find(|plugin| plugin.id == id).cloned();
            found.ok_or_else(|| format!("There is no {}.", String::from_utf8_lossy(code)))
        };
        APPLE.into_iter().map(find).collect()
    }

    /// The instrument and the effect of `crates/plugin-host/examples/clap_fixture.rs`, which
    /// do so much for each frame.
    pub fn with_load(steps: usize) -> Result<Vec<PluginInfo>, String> {
        let make = || -> io::Result<_> {
            let library = env::current_exe()?.with_file_name("libclap_fixture.dylib");
            let bundle = folder().join("Load.clap");
            let code = bundle.join("Contents/MacOS");
            fs::create_dir_all(&code)?;
            fs::copy(library, code.join("Fixture"))?;
            fs::write(bundle.join("load"), steps.to_string())?;
            fs::write(bundle.join("Contents/Info.plist"), PLIST)?;
            Ok(bundle)
        };
        let bundle = make().map_err(|error| {
            format!("Build the plug-in first, see scripts/bench-tracks.sh: {error}")
        })?;
        let found = scan_bundle(&bundle, Duration::from_secs(30));
        let found = found.map_err(|error| error.to_string())?;
        let named = |name| found.iter().find(|plugin| plugin.clap_id == name).cloned();
        let both = [named("org.moss.synth"), named("org.moss.gain")];
        both.into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| "The plug-in is another one.".into())
    }

    const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundleIdentifier</key><string>org.moss.load</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>"#;

    pub fn load_here(plugin: &PluginInfo, buffer: u32) -> Result<Box<dyn AudioProcessor>, String> {
        let config = AudioConfig {
            sample_rate: SAMPLE_RATE,
            buffer_frames: buffer,
        };
        load_unprotected(plugin, config)
    }
}
