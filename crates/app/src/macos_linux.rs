//! The macOS extras on Linux: the callers stay unchanged, and each extra but the Trash either
//! does nothing or refuses.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{App, CursorStyle, GpuSpecs, Hsla, Task, Window};

/// GPUI starts without a window when the environment names no display server.
const DISPLAY_VARIABLES: [&str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];

/// Why Moss cannot show a window here, if it cannot.
pub fn display_problem() -> Option<String> {
    display_problem_in(|name| std::env::var_os(name))
}

fn display_problem_in(variable: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let names_one = DISPLAY_VARIABLES
        .iter()
        .any(|name| variable(name).is_some_and(|value| !value.is_empty()));
    (!names_one).then(|| {
        format!(
            "Moss needs a Wayland or X11 desktop, and none of {} is set.",
            DISPLAY_VARIABLES.join(", ")
        )
    })
}

/// Ends Moss if the first window has no Vulkan GPU to draw with: GPUI would
/// otherwise show nothing, or draw slowly on the CPU.
#[cfg(not(test))]
pub fn require_vulkan_gpu(window: &Window) {
    static CHECKED: std::sync::Once = std::sync::Once::new();
    CHECKED.call_once(|| {
        if let Some(problem) = gpu_problem(window.gpu_specs()) {
            eprintln!("{problem}");
            std::process::exit(1);
        }
    });
}

fn gpu_problem(specs: Option<GpuSpecs>) -> Option<String> {
    const ADVICE: &str = "Install the Vulkan driver for your graphics card.";
    match specs {
        None => Some(format!("Moss found no Vulkan GPU to draw with. {ADVICE}")),
        Some(specs) if specs.is_software_emulated => Some(format!(
            "Moss found no Vulkan GPU, only {} drawing on the CPU. {ADVICE}",
            specs.device_name
        )),
        Some(_) => None,
    }
}

/// Into the Trash of the home folder. No test may call it, or it fills the one of a person. An
/// agent reads the error, too, so it is in English.
pub(crate) fn trash(path: &Path) -> Result<(), String> {
    let trash = home_trash().ok_or(n!("Moss cannot find your home folder.").0)?;
    move_into(&trash, path, SystemTime::now()).map_err(|error| match error.kind() {
        ErrorKind::CrossesDevices => {
            n!("It is on another disk than the Trash. Choose Show in Files and delete it there.")
                .0
                .into()
        }
        _ => error.to_string(),
    })
}

/// Whether [`trash`] can move it there. It never copies, so it reaches no other disk.
pub(crate) fn can_trash(path: &Path) -> bool {
    home_trash().is_some_and(|trash| is_on_the_disk_of(path, &trash))
}

fn home_trash() -> Option<PathBuf> {
    Some(crate::args::data_home()?.join("Trash"))
}

/// Also if one of them is not there yet: then where it would be made.
fn is_on_the_disk_of(path: &Path, other: &Path) -> bool {
    let disk = |path: &Path| {
        path.ancestors()
            .find_map(|it| Some(it.metadata().ok()?.dev()))
    };
    disk(path).is_some_and(|it| disk(other) == Some(it))
}

/// The ending of what tells file managers where something in the Trash was.
const NOTE: &str = ".trashinfo";

/// By the rule of freedesktop.org, so that every file manager can put it back: first the note that
/// says where it was, then the thing itself. Never copies and never deletes.
fn move_into(trash: &Path, path: &Path, at: SystemTime) -> io::Result<()> {
    let name = path.file_name().filter(|_| path.is_absolute());
    let name = name.ok_or(ErrorKind::InvalidInput)?;
    let [files, info] = ["files", "info"].map(|folder| trash.join(folder));
    for folder in [&files, &info] {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let note = note(path, at);
    for number in 1..10_000 {
        let mut name = name_in_trash(name);
        if number > 1 {
            name.push(format!(".{number}"));
        }
        let place = files.join(&name);
        // Moving would put it into the place of an empty folder without a word.
        if place.symlink_metadata().is_ok() {
            continue;
        }
        name.push(NOTE);
        let about = info.join(name);
        let mut file = match File::create_new(&about) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        let written = file.write_all(note.as_bytes());
        let moved = written.and_then(|()| fs::rename(path, &place));
        return moved.inspect_err(|_| drop(fs::remove_file(&about)));
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Short enough that its note still has a name that Linux takes.
fn name_in_trash(name: &OsStr) -> OsString {
    /// Of 255 bytes, without the number and the ending of the note.
    const LONGEST: usize = 255 - ".9999".len() - NOTE.len();
    match name.to_str() {
        _ if name.len() <= LONGEST => name.to_owned(),
        Some(text) => text[..text.floor_char_boundary(LONGEST)].into(),
        None => OsStr::from_bytes(&name.as_bytes()[..LONGEST]).to_owned(),
    }
}

/// What a file manager reads to put it back.
fn note(path: &Path, at: SystemTime) -> String {
    let mut text = String::from("[Trash Info]\nPath=");
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'/' | b'-' | b'.' | b'_' | b'~' => text.push(char::from(byte)),
            _ if byte.is_ascii_alphanumeric() => text.push(char::from(byte)),
            // Writing to a string cannot fail.
            _ => {
                let _ = write!(text, "%{byte:02X}");
            }
        }
    }
    text.push('\n');
    let fields = crate::project_window::history_panel::local_fields(at);
    if let Some([second, minute, hour, day, month, year, ..]) = fields {
        let (year, month) = (year + 1900, month + 1);
        let date = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
        let _ = writeln!(text, "DeletionDate={date}");
    }
    text
}

pub fn list_windows_in(_title: &str) {}

pub fn colour_title_bar(_window: &Window, _color: Hsla) {}

pub const LOOP_POINTER: CursorStyle = CursorStyle::IBeamCursorForVerticalLayout;

pub fn draw_loop_pointer() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Unknown,
    Granted,
    Denied,
}

/// See the one of the Mac.
pub const MICROPHONE_DENIED: &str = n!("Moss may not use the microphone.").0;

/// Linux has no permission to ask for; opening the input decides.
pub fn microphone() -> MicrophoneAccess {
    MicrophoneAccess::Granted
}

pub fn must_ask_for_microphone() -> bool {
    false
}

pub fn ask_for_microphone(_cx: &App) -> Task<MicrophoneAccess> {
    Task::ready(MicrophoneAccess::Granted)
}

pub struct Awake;

impl Awake {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::TempFolder;

    #[test]
    fn a_window_needs_a_vulkan_gpu_that_is_not_emulated() {
        let gpu = |is_software_emulated| GpuSpecs {
            is_software_emulated,
            device_name: "llvmpipe (LLVM 19.1.1, 256 bits)".into(),
            ..GpuSpecs::default()
        };

        let missing = gpu_problem(None).unwrap();
        let emulated = gpu_problem(Some(gpu(true))).unwrap();

        assert!(missing.contains("no Vulkan GPU"), "{missing}");
        assert!(emulated.contains("no Vulkan GPU") && emulated.contains("llvmpipe"));
        assert_eq!(gpu_problem(Some(gpu(false))), None);
    }

    #[test]
    fn any_one_display_variable_is_enough() {
        for name in DISPLAY_VARIABLES {
            let problem = display_problem_in(|asked| (asked == name).then(|| ":0".into()));
            assert_eq!(problem, None, "{name}");
        }
    }

    #[test]
    fn an_inherited_wayland_socket_alone_is_a_problem() {
        let problem = display_problem_in(|asked| (asked == "WAYLAND_SOCKET").then(|| "3".into()));

        assert!(problem.is_some_and(|text| !text.contains("WAYLAND_SOCKET")));
    }

    #[test]
    fn no_display_or_only_empty_ones_is_a_problem_that_names_them() {
        let unset = display_problem_in(|_| None).unwrap();
        let empty = display_problem_in(|_| Some(OsString::new()));

        for name in DISPLAY_VARIABLES {
            assert!(unset.contains(name), "{unset}");
        }
        assert_eq!(empty, Some(unset));
    }

    /// Makes a song there, with something in it.
    fn song(folder: &Path, name: &str, inside: &str) -> PathBuf {
        let song = folder.join(name);
        fs::create_dir_all(song.join("files")).unwrap();
        fs::write(song.join("changes.log"), inside).unwrap();
        song
    }

    /// Everything that lies in a folder.
    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let names = entries.map(|it| it.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    /// Where the note says that it was, as a file manager reads it.
    fn old_place(note: &str) -> PathBuf {
        let path = note.lines().find_map(|line| line.strip_prefix("Path="));
        let mut parts = path.unwrap().split('%');
        let mut bytes = parts.next().unwrap().as_bytes().to_vec();
        for part in parts {
            bytes.push(u8::from_str_radix(&part[..2], 16).unwrap());
            bytes.extend(part[2..].bytes());
        }
        OsStr::from_bytes(&bytes).into()
    }

    #[test]
    fn what_goes_into_the_trash_can_be_put_back() {
        let dir = TempFolder::new("linux-trash");
        let trash = dir.path().join("share/Trash");
        let old = song(&dir.path().join("100 % new"), "My Song 歌.moss", "kept");
        // Moss holds it closed meanwhile.
        let lock = File::open(old.join("changes.log")).unwrap();
        lock.try_lock().unwrap();

        move_into(&trash, &old, SystemTime::now()).unwrap();

        assert!(!old.exists());
        let note = fs::read_to_string(trash.join("info/My Song 歌.moss.trashinfo")).unwrap();
        let lines: Vec<_> = note.lines().collect();
        assert_eq!(lines[0], "[Trash Info]");
        let shape = |c: char| if c.is_ascii_digit() { '0' } else { c };
        let date: String = lines[2].chars().map(shape).collect();
        assert_eq!(date, "DeletionDate=0000-00-00T00:00:00");
        for folder in ["", "files", "info"] {
            let mode = trash.join(folder).metadata().unwrap().mode();
            assert_eq!(
                mode & 0o777,
                0o700,
                "nobody else reads what is in {folder:?}"
            );
        }
        assert!(lines[1].is_ascii(), "{}", lines[1]);
        assert_eq!(old_place(&note), old);
        fs::rename(trash.join("files/My Song 歌.moss"), &old).unwrap();
        assert_eq!(fs::read(old.join("changes.log")).unwrap(), b"kept");
    }

    #[test]
    fn two_of_the_same_name_both_stay_in_the_trash() {
        let dir = TempFolder::new("linux-trash");
        let trash = dir.path().join("Trash");
        for (number, inside) in ["first", "second", "third"].into_iter().enumerate() {
            let song = song(dir.path(), "Song.moss", inside);
            if number == 1 {
                // An empty folder of another program, which has no note.
                fs::create_dir(trash.join("files/Song.moss.2")).unwrap();
            }
            move_into(&trash, &song, SystemTime::now()).unwrap();
        }
        let inside = |name: &str| fs::read_to_string(trash.join("files").join(name));
        assert_eq!(inside("Song.moss/changes.log").unwrap(), "first");
        assert_eq!(inside("Song.moss.3/changes.log").unwrap(), "second");
        assert_eq!(inside("Song.moss.4/changes.log").unwrap(), "third");
        let notes = [".3", ".4", ""].map(|number| format!("Song.moss{number}.trashinfo"));
        assert_eq!(names(&trash.join("info")), notes);
    }

    #[test]
    fn the_longest_name_still_gets_a_note() {
        let dir = TempFolder::new("linux-trash");
        let trash = dir.path().join("Trash");
        // 254 bytes, and no place to cut them at 240.
        let name = format!("ab{}", "歌".repeat(84));
        for _ in 0..2 {
            let song = song(dir.path(), &name, "kept");
            move_into(&trash, &song, SystemTime::now()).unwrap();
            assert!(!song.exists());
        }
        let notes = names(&trash.join("info"));
        assert_eq!(notes.len(), 2);
        for note in notes {
            let note = fs::read_to_string(trash.join("info").join(note)).unwrap();
            assert_eq!(old_place(&note), dir.path().join(&name));
        }
    }

    #[test]
    fn the_trash_of_the_home_folder_reaches_only_its_own_disk() {
        let dir = TempFolder::new("linux-trash");
        let song = song(dir.path(), "Song.moss", "");
        assert!(is_on_the_disk_of(&song, &dir.path().join("share/Trash")));
        // This one is always apart.
        assert!(!is_on_the_disk_of(&song, Path::new("/proc/Trash")));
    }

    #[test]
    fn what_cannot_be_moved_stays_and_leaves_no_note() {
        let dir = TempFolder::new("linux-trash");
        let trash = dir.path().join("Trash");
        let gone = dir.path().join("Gone.moss");
        assert!(move_into(&trash, &gone, SystemTime::now()).is_err());
        assert!(names(&trash.join("info")).is_empty());

        // A folder cannot go into itself.
        let around = song(dir.path(), "Around.moss", "kept");
        let inner = around.join("Trash");
        assert!(move_into(&inner, &around, SystemTime::now()).is_err());
        assert!(names(&inner.join("info")).is_empty());

        let song = song(dir.path(), "Song.moss", "kept");
        let file = dir.path().join("No folder");
        fs::write(&file, "").unwrap();
        assert!(move_into(&file, &song, SystemTime::now()).is_err());
        assert!(move_into(&trash, Path::new("Song.moss"), SystemTime::now()).is_err());
        for song in [song, around] {
            assert_eq!(fs::read(song.join("changes.log")).unwrap(), b"kept");
        }
    }

    #[test]
    fn the_microphone_is_granted_without_asking() {
        assert_eq!(microphone(), MicrophoneAccess::Granted);
        assert!(!must_ask_for_microphone());
    }

    #[gpui::test]
    fn asking_for_the_microphone_answers_granted(cx: &mut gpui::TestAppContext) {
        let answer = cx.update(|cx| ask_for_microphone(cx));
        assert_eq!(
            cx.foreground_executor().block_test(answer),
            MicrophoneAccess::Granted
        );
    }
}
