//! Preferences belong to this Mac. They never go into a project.

pub(super) mod plugins_tab;

use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::ffi::{CStr, c_char, c_void};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use moss_midi_input::InputId;
use moss_project_model::{
    InputChannels, OverlappingAudio, OverlappingMidi, PersonId, project_file,
};
use moss_project_session::{KEYBOARD_TRANSPOSE, MOST_VOLUME_DB};
use moss_ui_kit::words::{self, Text};

use crate::interface_size;

pub const BUFFER_SIZES: [u32; 6] = [32, 64, 128, 256, 512, 1024];
pub const COLORS: usize = crate::widgets::theme::TRACK_COLOURS;
pub const DELAYS: std::ops::RangeInclusive<i32> = -5000..=5000;
const FILE: &str = "settings.txt";

/// Its `Display` is for the history and for agents.
pub fn input_name(input: InputChannels) -> String {
    let number = u32::from(input.first) + 1;
    match input.stereo {
        false => t!("Input {number}", number),
        true => t!("Input {number}–{next}", number, next = number + 1),
    }
}

/// For several tracks. Each takes the next input.
pub fn inputs_from(input: InputChannels) -> String {
    t!("{input} and following", input = input_name(input))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSettings {
    /// None follows the system default, even when it changes.
    pub output: Option<String>,
    pub input: Option<String>,
    pub buffer_frames: u32,
    pub input_channel: u16,
    pub input_is_stereo: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            output: None,
            input: None,
            buffer_frames: 128,
            input_channel: 0,
            input_is_stereo: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MoveAutomation {
    Never,
    Always,
    #[default]
    Ask,
}

impl MoveAutomation {
    pub const ALL: [Self; 3] = [Self::Never, Self::Always, Self::Ask];

    pub fn label(self) -> Text {
        match self {
            Self::Never => n!("Never"),
            Self::Always => n!("Always"),
            Self::Ask => n!("Ask"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Always => "always",
            Self::Ask => "ask",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub audio: AudioSettings,
    pub software_monitoring: bool,
    pub auto_input_monitoring: bool,
    pub count_in_bars: u8,
    pub input_quantize: Option<moss_project_model::Ticks>,
    pub overlapping_audio: OverlappingAudio,
    pub overlapping_midi: OverlappingMidi,
    pub move_automation: MoveAutomation,
    pub metronome_while_recording: bool,
    /// Samples, signed.
    pub recording_delay: i32,
    pub disabled_midi: BTreeMap<InputId, String>,
    /// Semitones, for MIDI keyboards and Musical Typing.
    pub keyboard_transpose: i8,
    pub hears_call: bool,
    /// None is the same as the input of recordings.
    pub call_input: Option<InputChannels>,
    /// In dB. Minus infinity silences somebody.
    pub voice_volumes: BTreeMap<PersonId, f32>,
    pub name: String,
    /// Without one, everybody in a project gets a different colour.
    pub color: Option<usize>,
    /// The code of a language, also one that only another Moss knows. None is that of the
    /// computer.
    pub language: Option<String>,
    /// One of [`interface_size::SIZES`].
    pub interface_size: u16,
    pub agents: bool,
    pub update_by_itself: bool,
    /// Whether the New Track window shows its Details.
    pub new_track_details: bool,
    unknown: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            audio: AudioSettings::default(),
            software_monitoring: true,
            auto_input_monitoring: true,
            count_in_bars: 1,
            input_quantize: None,
            overlapping_audio: OverlappingAudio::default(),
            overlapping_midi: OverlappingMidi::default(),
            move_automation: MoveAutomation::default(),
            metronome_while_recording: true,
            recording_delay: 0,
            disabled_midi: BTreeMap::new(),
            keyboard_transpose: 0,
            hears_call: true,
            call_input: None,
            voice_volumes: BTreeMap::new(),
            name: first_name(),
            color: None,
            language: None,
            interface_size: interface_size::USUAL,
            agents: false,
            update_by_itself: true,
            new_track_details: false,
            unknown: Vec::new(),
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn first_name() -> String {
    let variable = if cfg!(windows) { "USERNAME" } else { "USER" };
    std::env::var(variable).unwrap_or_else(|_| "Musician".into())
}

#[cfg(target_os = "macos")]
fn first_name() -> String {
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {
        fn NSFullUserName() -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(
            s: *const c_void,
            out: *mut c_char,
            len: isize,
            encoding: u32,
        ) -> bool;
    }
    const UTF8: u32 = 0x0800_0100;
    let mut buf = [0; 1024];
    // SAFETY: Foundation's NSString is a borrowed CFString. A successful
    // conversion writes a terminated string within the supplied buffer.
    unsafe {
        let name = NSFullUserName();
        if !name.is_null()
            && CFStringGetCString(name, buf.as_mut_ptr(), buf.len() as isize, UTF8)
            && let Ok(full) = CStr::from_ptr(buf.as_ptr()).to_str()
            && let Some(first) = full.split_whitespace().next()
        {
            return first.to_owned();
        }
    }
    std::env::var("USER").unwrap_or_else(|_| "Musician".into())
}

/// The languages of the computer, for [`start_language`].
pub fn of_computer() -> Vec<String> {
    // Without a locale, gettext does not look at LANGUAGE, but sys-locale does.
    if cfg!(target_os = "linux") && has_no_locale(|name| std::env::var(name).ok()) {
        return Vec::new();
    }
    sys_locale::get_locales()
        .filter(|it| !it.is_empty())
        .collect()
}

/// It is C then, as for `LC_ALL=C moss`.
fn has_no_locale(var: impl Fn(&str) -> Option<String>) -> bool {
    let set = [var("LC_ALL"), var("LC_MESSAGES"), var("LANG")];
    let mut set = set.into_iter().flatten().filter(|it| !it.is_empty());
    let locale = set.next().unwrap_or_default();
    matches!(locale.split('.').next(), Some("" | "C" | "POSIX"))
}

/// Before Moss reads the rest of the settings, as that can already have to say something.
pub fn start_language(computer: Vec<String>, folder: Option<&Path>) {
    words::follow(computer);
    words::start(words::chosen(folder.and_then(language).as_deref()));
}

/// For the only window that can open before Moss has read the rest of the settings.
pub fn interface_size(folder: &Path) -> Option<u16> {
    let text = fs::read_to_string(folder.join(FILE)).ok()?;
    Some(Settings::parse(&text)?.interface_size)
}

/// It repairs nothing.
fn language(folder: &Path) -> Option<String> {
    let text = fs::read_to_string(folder.join(FILE)).ok()?;
    Settings::parse(&text)?.language
}

impl Settings {
    /// A missing file is normal. Return a message if we recovered a broken one.
    pub fn load(folder: &Path) -> io::Result<(Self, Option<String>)> {
        let path = folder.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Self::default(), None)),
            Err(e) => return Err(e),
        };
        if let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(settings) = Self::parse(text)
        {
            return Ok((settings, None));
        }

        // A previous launch may have had the same process ID.
        let backup = loop {
            let backup = folder.join(format!("settings-{}.damaged", unique_suffix()));
            if !backup.try_exists()? {
                break backup;
            }
        };
        fs::rename(path, &backup)?;
        let settings = Self::default();
        settings.save(folder)?;
        Ok((
            settings,
            Some(t!(
                "Moss restored the defaults. The damaged settings are in {file}.",
                file = backup.display()
            )),
        ))
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                n!("Invalid settings").0,
            ));
        }
        fs::create_dir_all(folder)?;
        // Each running copy writes a different file in the same directory.
        let tmp = folder.join(format!(".settings-{}.tmp", unique_suffix()));
        let mut file = File::create_new(&tmp)?;
        file.write_all(self.encode().as_bytes())
            .and_then(|_| file.sync_all())
            .and_then(|_| project_file::replace(&tmp, &folder.join(FILE)))
            .inspect_err(|_| {
                let _ = fs::remove_file(tmp);
            })
    }

    fn valid(&self) -> bool {
        BUFFER_SIZES.contains(&self.audio.buffer_frames)
            && self.count_in_bars <= 2
            && self
                .input_quantize
                .is_none_or(|grid| (1..=moss_project_model::MAX_TIME).contains(&grid))
            && DELAYS.contains(&self.recording_delay)
            && self.color.is_none_or(|color| color < COLORS)
            && self.audio.output.as_ref().is_none_or(|id| !id.is_empty())
            && self.audio.input.as_ref().is_none_or(|id| !id.is_empty())
    }

    fn encode(&self) -> String {
        let device = |id: &Option<String>| id.as_deref().map_or_else(|| "system".into(), quote);
        let mut lines = vec![
            format!("audio.output = {}", device(&self.audio.output)),
            format!("audio.input = {}", device(&self.audio.input)),
            format!("audio.buffer_frames = {}", self.audio.buffer_frames),
            format!("audio.input_channel = {}", self.audio.input_channel),
            format!("audio.input_is_stereo = {}", self.audio.input_is_stereo),
            format!(
                "recording.input_quantize = {}",
                self.input_quantize.unwrap_or(0)
            ),
            format!("audio.software_monitoring = {}", self.software_monitoring),
            format!(
                "recording.auto_input_monitoring = {}",
                self.auto_input_monitoring
            ),
            format!("recording.count_in_bars = {}", self.count_in_bars),
            format!(
                "recording.overlapping_audio = {}",
                self.overlapping_audio.name()
            ),
            format!(
                "recording.overlapping_midi = {}",
                self.overlapping_midi.name()
            ),
            format!("recording.metronome = {}", self.metronome_while_recording),
            format!("recording.delay = {}", self.recording_delay),
            format!(
                "automation.move_with_regions = {}",
                self.move_automation.name()
            ),
            format!("midi.keyboard_transpose = {}", self.keyboard_transpose),
            format!("call.hear = {}", self.hears_call),
            format!("me.name = {}", quote(&self.name)),
            format!("interface.size = {}", self.interface_size),
            format!("agents.enabled = {}", self.agents),
            format!("updates.automatic = {}", self.update_by_itself),
            format!("new_track.details = {}", self.new_track_details),
        ];
        lines.extend(self.color.map(|color| format!("me.color = {color}")));
        lines.extend((self.language.iter()).map(|code| format!("language = {code}")));
        if let Some(input) = self.call_input {
            let kind = if input.stereo { "stereo" } else { "mono" };
            lines.push(format!("call.input = {} {kind}", input.first));
        }
        for (id, db) in &self.voice_volumes {
            lines.push(format!("call.volume.{:032x} = {db}", id.raw()));
        }
        for (id, name) in &self.disabled_midi {
            lines.push(format!("midi.disabled.{id} = {}", quote(name)));
        }
        lines.extend_from_slice(&self.unknown);
        lines.join("\n") + "\n"
    }

    fn parse(text: &str) -> Option<Self> {
        let mut settings = Self::default();
        let mut seen = std::collections::HashSet::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (key, value) = line.split_once('=')?;
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() || !seen.insert(key) {
                return None;
            }
            match key {
                "audio.output" | "audio.input" => {
                    let id = if value == "system" {
                        None
                    } else {
                        Some(unquote(value)?)
                    };
                    // Early builds for Linux offered PipeWire's names for its default, too.
                    #[cfg(target_os = "linux")]
                    let id = id.filter(|id: &String| match id.as_str() {
                        "output_default" | "sink_default" => key != "audio.output",
                        "input_default" => key != "audio.input",
                        _ => true,
                    });
                    if key == "audio.output" {
                        settings.audio.output = id;
                    } else {
                        settings.audio.input = id;
                    }
                }
                "audio.software_monitoring" => settings.software_monitoring = value.parse().ok()?,
                "recording.auto_input_monitoring" => {
                    settings.auto_input_monitoring = value.parse().ok()?
                }
                "audio.buffer_frames" => settings.audio.buffer_frames = value.parse().ok()?,
                "audio.input_channel" => settings.audio.input_channel = value.parse().ok()?,
                "audio.input_is_stereo" => settings.audio.input_is_stereo = value.parse().ok()?,
                "recording.input_quantize" => {
                    let grid = value.parse().ok()?;
                    settings.input_quantize = (grid != 0).then_some(grid);
                }
                "recording.count_in_bars" => settings.count_in_bars = value.parse().ok()?,
                "recording.metronome" => settings.metronome_while_recording = value.parse().ok()?,
                "recording.delay" => settings.recording_delay = value.parse().ok()?,
                // A later version may write these in another way. That is no damage.
                "recording.overlapping_audio" => {
                    settings.overlapping_audio = OverlappingAudio::named(value).unwrap_or_default();
                }
                "recording.overlapping_midi" => {
                    settings.overlapping_midi = OverlappingMidi::named(value).unwrap_or_default();
                }
                "automation.move_with_regions" => {
                    settings.move_automation = MoveAutomation::ALL
                        .into_iter()
                        .find(|it| it.name() == value)
                        .unwrap_or_default();
                }
                "midi.keyboard_transpose" => {
                    let semitones = value.parse().ok();
                    settings.keyboard_transpose = semitones
                        .filter(|it| KEYBOARD_TRANSPOSE.contains(it))
                        .unwrap_or(0);
                }
                "call.hear" => settings.hears_call = value.parse().unwrap_or(true),
                "call.input" => settings.call_input = input_channels(value),
                "me.name" => settings.name = unquote(value)?,
                "language" => settings.language = Some(value.to_owned()),
                "interface.size" => {
                    let percent = value.parse().ok();
                    settings.interface_size = percent
                        .filter(|it| interface_size::SIZES.contains(it))
                        .unwrap_or(interface_size::USUAL);
                }
                "agents.enabled" => settings.agents = value.parse().ok()?,
                "updates.automatic" => settings.update_by_itself = value.parse().ok()?,
                "new_track.details" => settings.new_track_details = value.parse().unwrap_or(false),
                "me.color" => settings.color = Some(value.parse().ok()?),
                _ => {
                    if let Some(id) = key.strip_prefix("midi.disabled.") {
                        settings
                            .disabled_midi
                            .insert(id.parse().ok()?, unquote(value)?);
                    } else if let Some(id) = key.strip_prefix("call.volume.") {
                        (settings.voice_volumes).extend(voice_volume(id, value));
                    } else {
                        settings.unknown.push(line.to_owned());
                    }
                }
            }
        }
        (!seen.is_empty() && settings.valid()).then_some(settings)
    }
}

fn input_channels(value: &str) -> Option<InputChannels> {
    let (first, kind) = value.split_once(' ')?;
    Some(InputChannels {
        first: first.parse().ok()?,
        stereo: match kind {
            "stereo" => true,
            "mono" => false,
            _ => return None,
        },
    })
}

fn voice_volume(id: &str, value: &str) -> Option<(PersonId, f32)> {
    let id = u128::from_str_radix(id, 16).ok()?;
    let db = value
        .parse::<f32>()
        .ok()
        .filter(|db| db.is_finite() || *db == f32::NEG_INFINITY)?;
    Some((PersonId::from_raw(id), db.min(MOST_VOLUME_DB)))
}

fn unique_suffix() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn quote(value: &str) -> String {
    let value = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{value}\"")
}

fn unquote(value: &str) -> Option<String> {
    let mut chars = value.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        result.push(match c {
            '"' => return None,
            '\\' => match chars.next()? {
                'n' => '\n',
                'r' => '\r',
                c @ ('"' | '\\') => c,
                _ => return None,
            },
            c => c,
        });
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_values_do_not_select_a_channel_boost_a_voice_or_shift_the_keyboard() {
        let settings = Settings::parse(
            "call.input = 7 future
midi.keyboard_transpose = 25
call.volume.1 = inf
call.volume.2 = NaN
call.volume.3 = -inf
call.hear = false",
        )
        .unwrap();
        assert_eq!(settings.call_input, None);
        assert_eq!(settings.keyboard_transpose, 0);
        assert!(!settings.hears_call);
        assert_eq!(settings.voice_volumes.len(), 1);
        assert_eq!(
            settings.voice_volumes[&PersonId::from_raw(3)],
            f32::NEG_INFINITY
        );
        assert_eq!(Settings::parse(&settings.encode()), Some(settings));
    }

    #[test]
    fn a_way_to_record_that_only_a_later_version_knows_is_no_damage() {
        let settings = Settings::parse("recording.overlapping_audio = tracks").unwrap();
        assert_eq!(settings.overlapping_audio, OverlappingAudio::TakeFolder);
        let settings = Settings::parse("recording.overlapping_midi = tracks").unwrap();
        assert_eq!(settings.overlapping_midi, OverlappingMidi::Merge);
    }

    #[test]
    fn moving_automation_asks_until_a_choice_is_known() {
        for text in [
            "recording.count_in_bars = 1",
            "automation.move_with_regions = future",
        ] {
            let settings = Settings::parse(text).unwrap();
            assert_eq!(settings.move_automation, MoveAutomation::Ask);
            assert_eq!(Settings::parse(&settings.encode()), Some(settings));
        }
        for (name, choice) in [
            ("never", MoveAutomation::Never),
            ("always", MoveAutomation::Always),
            ("ask", MoveAutomation::Ask),
        ] {
            let line = format!("automation.move_with_regions = {name}");
            let settings = Settings::parse(&line).unwrap();
            assert_eq!(settings.move_automation, choice);
            let saved = settings.encode();
            assert!(saved.lines().any(|it| it == line));
            assert_eq!(Settings::parse(&saved), Some(settings));
        }
    }

    #[test]
    fn settings_from_0_2_1_keep_the_input_and_disabled_keyboards() {
        let old = include_str!("../../../project-session/tests/fixtures/0.2.1/settings.txt");
        let settings = Settings::parse(old).unwrap();
        assert_eq!(settings.name, "Nova");
        assert!(
            settings.hears_call
                && settings.call_input.is_none()
                && settings.voice_volumes.is_empty()
        );
        assert_eq!(settings.audio.input_channel, 6);
        assert!(settings.audio.input_is_stereo);
        assert_eq!(settings.recording_delay, -371);
        assert_eq!(settings.disabled_midi[&-18], "Stage");
        assert!(!settings.update_by_itself && !settings.agents);
        assert!(settings.software_monitoring && settings.auto_input_monitoring);
    }

    /// Where a test can put its settings.
    fn no_folder() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("moss-settings-{}", unique_suffix()));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_saved_name_for_the_default_is_the_system_setting() {
        for (output, input) in [
            ("sink_default", "input_default"),
            ("output_default", "input_default"),
        ] {
            let text = format!("audio.output = \"{output}\"\naudio.input = \"{input}\"\n");
            let audio = Settings::parse(&text).unwrap().audio;
            assert_eq!((audio.output, audio.input), (None, None));
        }
        // As an input, it records what plays.
        let audio = Settings::parse("audio.input = \"sink_default\"\n").unwrap();
        assert_eq!(audio.audio.input.as_deref(), Some("sink_default"));
    }

    #[test]
    fn round_trip_keeps_unknown_keys_and_device_names() {
        let dir = no_folder();
        let (mut settings, warning) = Settings::load(&dir).unwrap();
        assert_eq!(warning, None);
        assert_eq!(settings.audio.buffer_frames, 128);
        assert_eq!(settings.count_in_bars, 1);
        assert!(settings.software_monitoring && settings.auto_input_monitoring);
        settings.software_monitoring = false;
        settings.auto_input_monitoring = false;
        assert!(settings.metronome_while_recording);
        assert_eq!(settings.recording_delay, 0);
        settings.audio.output = Some("system".into());
        settings.audio.input = Some("in = 3".into());
        settings.audio.buffer_frames = 32;
        settings.count_in_bars = 0;
        assert_eq!(settings.overlapping_audio, OverlappingAudio::TakeFolder);
        settings.overlapping_audio = OverlappingAudio::NewRegion;
        assert_eq!(settings.overlapping_midi, OverlappingMidi::Merge);
        settings.overlapping_midi = OverlappingMidi::TakeFolder;
        settings.metronome_while_recording = false;
        settings.recording_delay = -5000;
        settings.disabled_midi.insert(-31, "Keys = \"A\"".into());
        settings.keyboard_transpose = -24;
        assert!(!settings.new_track_details);
        settings.new_track_details = true;
        settings.name = " 冬\\天\r\n ".into();
        settings.color = Some(7);
        settings.update_by_itself = false;
        settings.save(&dir).unwrap();
        let path = dir.join(FILE);
        let future = "future =  some = value";
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(future.as_bytes())
            .unwrap();
        let (loaded, warning) = Settings::load(&dir).unwrap();
        settings.unknown.push(future.into());
        assert_eq!((loaded.clone(), warning), (settings, None));
        loaded.save(&dir).unwrap();
        assert!(fs::read_to_string(path).unwrap().contains(future));
        let mut invalid = loaded.clone();
        invalid.audio.buffer_frames = 48;
        assert_eq!(
            invalid.save(&dir).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(Settings::load(&dir).unwrap().0, loaded);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_a_locale_linux_speaks_english() {
        for (set, is_none) in [
            (&[][..], true),
            (&[("LANGUAGE", "zh_CN:zh")], true),
            (&[("LANG", "C")], true),
            (&[("LANG", "C.UTF-8")], true),
            (&[("LC_ALL", "POSIX"), ("LANG", "zh_CN.UTF-8")], true),
            (&[("LC_ALL", ""), ("LANG", "zh_CN.UTF-8")], false),
            (&[("LC_MESSAGES", "zh_CN.UTF-8"), ("LANG", "C")], false),
            (&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "zh_CN")], false),
        ] {
            let value = |name: &str| {
                let found = set.iter().find(|(it, _)| *it == name);
                found.map(|(_, value)| (*value).to_owned())
            };
            assert_eq!(has_no_locale(value), is_none, "{set:?}");
        }
    }

    #[test]
    fn the_language_is_kept_also_if_only_another_moss_knows_it() {
        let dir = no_folder();
        assert_eq!(language(&dir), None);
        let old = include_str!("../../../project-session/tests/fixtures/0.2.1/settings.txt");
        assert_eq!(Settings::parse(old).unwrap().language, None);
        for code in ["zh-Hans", "en", "tlh", "a = b", ""] {
            let line = format!("language = {code}");
            let settings = Settings::parse(&line).unwrap();
            assert_eq!(settings.language.as_deref(), Some(code));
            settings.save(&dir).unwrap();
            let saved = fs::read_to_string(dir.join(FILE)).unwrap();
            assert!(saved.lines().any(|it| it == line), "{saved}");
            assert_eq!(language(&dir).as_deref(), Some(code));
        }
        // Moss restores the defaults then.
        fs::write(dir.join(FILE), "language = zh-Hans\nbroken").unwrap();
        assert_eq!(language(&dir), None);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_size_of_the_interface_is_kept_and_an_unknown_one_is_the_usual_one() {
        let dir = no_folder();
        assert_eq!(interface_size(&dir), None);
        assert_eq!(Settings::default().interface_size, 100);
        for (text, percent) in [
            ("150", 150),
            ("200", 200),
            ("100", 100),
            ("400", 100),
            ("0", 100),
            ("-150", 100),
            ("large", 100),
            ("", 100),
        ] {
            let settings = Settings::parse(&format!("interface.size = {text}")).unwrap();
            // Windows has only one.
            let percent = if cfg!(windows) { 100 } else { percent };
            assert_eq!(settings.interface_size, percent, "{text}");
            settings.save(&dir).unwrap();
            assert_eq!(Settings::load(&dir).unwrap(), (settings, None));
            assert_eq!(interface_size(&dir), Some(percent));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_file_is_preserved_and_replaced_once() {
        let dir = no_folder();
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(FILE), b"\xff\x00").unwrap();
        let (settings, message) = Settings::load(&dir).unwrap();
        assert_eq!(settings, Settings::default());
        assert!(message.unwrap().contains(".damaged"));
        let backup = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p != &dir.join(FILE))
            .unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"\xff\x00");
        assert_eq!(Settings::load(&dir).unwrap(), (settings, None));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_invalid_values() {
        for line in [
            "",
            "broken",
            "audio.buffer_frames = 65",
            "recording.delay = -5001",
            "recording.delay = 5001",
            "recording.count_in_bars = 3",
            "me.color = 8",
            "me.name = \"oops",
            "midi.disabled.x = \"A\"",
            "me.color = 0\nme.color = 1",
        ] {
            assert!(Settings::parse(line).is_none(), "{line}");
        }
    }
}
