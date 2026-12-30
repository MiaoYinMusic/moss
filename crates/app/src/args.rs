//! Parse startup options and restart arguments.

use std::ffi::OsString;
use std::path::PathBuf;

use moss_project_model::demo;

const USAGE: &str = concat!(
    "\
usage: moss [options] [PROJECT.moss]
  --profile DIR   settings, recent projects and shared data in this folder, for a
                  second Moss next to the first
  --server-root FILE   trust this additional PEM certificate for sharing
  --server-resolve HOST=IP:PORT   override DNS for this sharing server
  --demo          open an invented project that is not kept
  --clips N       number of regions in the demo project (default 200)
  --buffer N      audio buffer size in frames (default: as in the settings)
  --play          start playing at once
  --mute          process audio but keep the speakers silent
  --bench         measure scrolling and zooming, print the result, quit
  --version       print the version of Moss and of this ",
    moss_project_session::computer!(),
    ", quit"
);

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub project: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub server_root: Option<PathBuf>,
    pub server_resolve: Option<(String, std::net::SocketAddr)>,
    pub demo: bool,
    pub clips: usize,
    pub buffer_frames: Option<u32>,
    pub play: bool,
    pub mute: bool,
    pub bench: bool,
    #[cfg(feature = "offscreen")]
    pub bench_offscreen: bool,
    /// Where to save a picture of the window, and after how long.
    #[cfg(feature = "capture")]
    pub capture: Option<(PathBuf, std::time::Duration)>,
    #[cfg(feature = "capture")]
    pub show: Option<String>,
    /// The name of a file in `ui-kit/languages`, `test`, `long`, or `settings` for what the
    /// profile says.
    #[cfg(feature = "drive")]
    pub language: Option<String>,
    /// As in a released Moss.
    #[cfg(feature = "drive")]
    pub without_alternatives: bool,
}

impl Args {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut parsed = Self {
            project: None,
            profile: None,
            server_root: None,
            server_resolve: None,
            demo: false,
            clips: 200,
            buffer_frames: None,
            play: false,
            mute: false,
            bench: false,
            #[cfg(feature = "offscreen")]
            bench_offscreen: false,
            #[cfg(feature = "capture")]
            capture: None,
            #[cfg(feature = "capture")]
            show: None,
            #[cfg(feature = "drive")]
            language: None,
            #[cfg(feature = "drive")]
            without_alternatives: false,
        };
        while let Some(arg) = args.next() {
            let name = arg.to_string_lossy().into_owned();
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
            };
            match name.as_str() {
                "--profile" => parsed.profile = Some(absolute(value()?)?),
                "--server-root" => parsed.server_root = Some(absolute(value()?)?),
                "--server-resolve" => {
                    let text = value()?;
                    let error =
                        "Use --server-resolve HOST=IP:PORT with a DNS name and a numeric address.";
                    let (host, dest) =
                        text.to_str().and_then(|s| s.split_once('=')).ok_or(error)?;
                    let dest = dest.parse::<std::net::SocketAddr>().map_err(|_| error)?;
                    format!("{host}:{}", dest.port())
                        .parse::<moss_sharing::Address>()
                        .map_err(|_| error)?;
                    parsed.server_resolve = Some((host.into(), dest));
                }
                "--demo" => parsed.demo = true,
                "--clips" => {
                    parsed.clips = number(&name, value()?)?;
                    if parsed.clips > demo::MAX_CLIPS {
                        return Err(format!("{name}: at most {}", demo::MAX_CLIPS));
                    }
                }
                "--buffer" => parsed.buffer_frames = Some(number(&name, value()?)?),
                "--play" => parsed.play = true,
                "--mute" => parsed.mute = true,
                "--bench" => parsed.bench = true,
                #[cfg(feature = "offscreen")]
                "--bench-offscreen" => parsed.bench_offscreen = true,
                #[cfg(feature = "capture")]
                "--show" => parsed.show = Some(value()?.to_string_lossy().into_owned()),
                #[cfg(feature = "drive")]
                "--without-alternatives" => parsed.without_alternatives = true,
                #[cfg(feature = "drive")]
                "--language" => parsed.language = Some(value()?.to_string_lossy().into_owned()),
                #[cfg(feature = "capture")]
                "--capture" => {
                    let path = value()?.into();
                    let seconds = number(&name, value()?)?;
                    parsed.capture = Some((path, std::time::Duration::from_secs(seconds)));
                }
                _ if name.starts_with('-') || parsed.project.is_some() => {
                    return Err(USAGE.to_owned());
                }
                _ => parsed.project = Some(absolute(arg)?),
            }
        }
        Ok(parsed)
    }

    /// The options for a Moss that takes the place of this one.
    pub fn for_restart(&self, project: Option<PathBuf>) -> Vec<OsString> {
        let mut args = Vec::new();
        if let Some(profile) = &self.profile {
            args.extend(["--profile".into(), profile.into()]);
        }
        if let Some(path) = &self.server_root {
            args.extend(["--server-root".into(), path.into()]);
        }
        if let Some((host, dest)) = &self.server_resolve {
            args.extend(["--server-resolve".into(), format!("{host}={dest}").into()]);
        }
        if let Some(frames) = self.buffer_frames {
            args.extend(["--buffer".into(), frames.to_string().into()]);
        }
        if self.mute {
            args.push("--mute".into());
        }
        args.extend(project.map(PathBuf::into_os_string));
        args
    }

    /// Where Moss keeps what belongs to its user, and not to a project.
    #[cfg(target_os = "macos")]
    pub fn profile_folder(&self) -> Result<PathBuf, String> {
        if let Some(folder) = &self.profile {
            return Ok(folder.clone());
        }
        let home = std::env::home_dir()
            .ok_or("Moss cannot find your home folder. Start it with --profile and a folder.")?;
        Ok(home.join("Library/Application Support/Moss"))
    }

    /// Where Moss keeps what belongs to its user, and not to a project. This part of a profile
    /// stays on the computer, because it holds sockets, locks and the names of its devices.
    #[cfg(windows)]
    pub fn profile_folder(&self) -> Result<PathBuf, String> {
        if let Some(folder) = &self.profile {
            return Ok(folder.clone());
        }
        let folder = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let folder = folder.filter(|folder| folder.is_absolute());
        folder.map(|folder| folder.join("Moss")).ok_or_else(|| {
            "Moss cannot find your folder for app data. Start it with --profile and a folder."
                .into()
        })
    }

    /// Where Moss keeps what belongs to its user, and not to a project.
    #[cfg(target_os = "linux")]
    pub fn profile_folder(&self) -> Result<PathBuf, String> {
        if let Some(folder) = &self.profile {
            return Ok(folder.clone());
        }
        data_home().map(|it| it.join("Moss")).ok_or_else(|| {
            "Moss cannot find your home folder. Start it with --profile and a folder.".into()
        })
    }
}

/// Where programs keep what belongs to their user, the Trash of all of them included.
#[cfg(target_os = "linux")]
pub(crate) fn data_home() -> Option<PathBuf> {
    data_home_in(std::env::var_os("XDG_DATA_HOME"), std::env::home_dir)
}

/// The XDG data folder, which must be absolute to count. The home folder is only
/// looked up when there is none.
#[cfg(target_os = "linux")]
fn data_home_in(
    data_home: Option<OsString>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match data_home.map(PathBuf::from) {
        Some(folder) if folder.is_absolute() => Some(folder),
        _ => Some(home()?.join(".local/share")),
    }
}

/// Also the name of the project comes from its path, and "." has none.
fn absolute(path: OsString) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    std::path::absolute(&path)
        .map_err(|error| format!("{} is not a folder. {error}", path.display()))
}

fn number<T: std::str::FromStr>(name: &str, value: OsString) -> Result<T, String> {
    let text = value.to_string_lossy();
    text.parse()
        .map_err(|_| format!("{name}: '{text}' is not a valid number\n\n{USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This path from the top of a disk.
    fn top(path: &str) -> PathBuf {
        std::path::absolute(PathBuf::from("/").join(path)).unwrap()
    }

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn reads_options_and_rejects_mistakes() {
        let args = parse(&["--clips", "1000", "--mute", "--profile", "/a b"]).unwrap();
        assert_eq!((args.clips, args.mute, args.play), (1000, true, false));
        assert_eq!(args.profile_folder(), Ok(top("a b")));
        assert_eq!(args.project, None);
        assert_eq!(args.buffer_frames, None);
        let args = parse(&["--mute", "/a/My Song.moss/"]).unwrap();
        assert_eq!(args.project.unwrap().file_stem().unwrap(), "My Song");
        assert!(parse(&["/a.moss", "/b.moss"]).is_err());
        assert!(parse(&["--clips"]).is_err());
        assert!(parse(&["--clips", "many"]).is_err());
        assert!(parse(&["--clips", "100000"]).is_ok());
        assert!(parse(&["--clips", "100001"]).is_err());
        assert!(parse(&["--nonsense"]).is_err());
    }

    /// It has a setting instead.
    #[test]
    fn a_released_moss_takes_no_language_as_an_option() {
        let args = parse(&["--language", "zh-Hans"]);
        #[cfg(feature = "drive")]
        assert_eq!(args.unwrap().language.as_deref(), Some("zh-Hans"));
        #[cfg(not(feature = "drive"))]
        assert_eq!(args, Err(USAGE.to_owned()));
    }

    /// It never shows them.
    #[test]
    fn a_released_moss_takes_no_option_about_alternatives() {
        let args = parse(&["--without-alternatives"]);
        #[cfg(feature = "drive")]
        assert!(args.unwrap().without_alternatives);
        #[cfg(not(feature = "drive"))]
        assert_eq!(args, Err(USAGE.to_owned()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn usage_on_linux_names_this_computer() {
        let usage = parse(&["--nonsense"]).unwrap_err();

        assert!(
            usage.ends_with("print the version of Moss and of this computer, quit"),
            "{usage}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keeps_what_belongs_to_a_user_in_an_absolute_xdg_data_home() {
        let home = || Some(PathBuf::from("/home/someone"));
        let folder = |xdg: Option<&str>| data_home_in(xdg.map(OsString::from), home);

        assert_eq!(folder(Some("/data")), Some(PathBuf::from("/data")));
        for xdg in [None, Some(""), Some("relative/data")] {
            assert_eq!(
                folder(xdg),
                Some(PathBuf::from("/home/someone/.local/share")),
                "{xdg:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_needs_no_home_folder_with_an_absolute_xdg_data_home() {
        let homeless = |xdg: Option<&str>| data_home_in(xdg.map(OsString::from), || None);

        assert_eq!(homeless(Some("/data")), Some(PathBuf::from("/data")));
        for xdg in [None, Some(""), Some("relative/data")] {
            assert_eq!(homeless(xdg), None, "{xdg:?}");
        }
    }

    #[test]
    fn sharing_overrides_survive_restart_and_never_need_a_lookup() {
        let args = parse(&[
            "--server-root",
            "/a b.pem",
            "--server-resolve",
            "relay.moss.test=127.0.0.1:8443",
        ])
        .unwrap();
        assert_eq!(
            Args::parse(args.for_restart(None).into_iter()).unwrap(),
            args
        );
        for bad in [
            "malformed",
            "relay.moss.test=other.test:8443",
            "127.0.0.1=127.0.0.1:8443",
        ] {
            assert!(parse(&["--server-resolve", bad]).is_err());
        }
    }

    #[test]
    fn a_restart_keeps_what_moss_was_started_with() {
        let args = parse(&[
            "--mute",
            "--buffer",
            "64",
            "--play",
            "--profile",
            "/a b",
            "/x.moss",
        ]);
        let options = args.unwrap().for_restart(Some(top("My Song.moss")));
        let again = Args::parse(options.into_iter()).unwrap();
        assert_eq!(again.project, Some(top("My Song.moss")));
        assert_eq!(again.profile, Some(top("a b")));
        assert_eq!((again.buffer_frames, again.mute), (Some(64), true));
        assert!(!again.play);
        assert!(parse(&[]).unwrap().for_restart(None).is_empty());
    }
}
