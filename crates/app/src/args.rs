use std::ffi::OsString;
use std::path::PathBuf;

use moss_model::demo;

const USAGE: &str = "\
usage: moss [options]
  --plugin PATH   load this .vst3 bundle at start (or set MOSS_PLUGIN)
  --clips N       number of clips in the demo project (default 200)
  --buffer N      audio buffer size in frames (default 256)
  --play          start playing at once
  --mute          process audio but keep the speakers silent
  --bench         measure scrolling and zooming, print the result, quit";

#[derive(Debug, PartialEq)]
pub struct Args {
    pub plugin: Option<PathBuf>,
    pub clips: usize,
    pub buffer_frames: u32,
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
}

impl Args {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut parsed = Self {
            plugin: std::env::var_os("MOSS_PLUGIN").map(PathBuf::from),
            clips: 200,
            buffer_frames: 256,
            play: false,
            mute: false,
            bench: false,
            #[cfg(feature = "offscreen")]
            bench_offscreen: false,
            #[cfg(feature = "capture")]
            capture: None,
            #[cfg(feature = "capture")]
            show: None,
        };
        while let Some(arg) = args.next() {
            let name = arg.to_string_lossy().into_owned();
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
            };
            match name.as_str() {
                "--plugin" => parsed.plugin = Some(value()?.into()),
                "--clips" => {
                    parsed.clips = number(&name, value()?)?;
                    if parsed.clips > demo::MAX_CLIPS {
                        return Err(format!("{name}: at most {}", demo::MAX_CLIPS));
                    }
                }
                "--buffer" => parsed.buffer_frames = number(&name, value()?)?,
                "--play" => parsed.play = true,
                "--mute" => parsed.mute = true,
                "--bench" => parsed.bench = true,
                #[cfg(feature = "offscreen")]
                "--bench-offscreen" => parsed.bench_offscreen = true,
                #[cfg(feature = "capture")]
                "--show" => parsed.show = Some(value()?.to_string_lossy().into_owned()),
                #[cfg(feature = "capture")]
                "--capture" => {
                    let path = value()?.into();
                    let seconds = number(&name, value()?)?;
                    parsed.capture = Some((path, std::time::Duration::from_secs(seconds)));
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(parsed)
    }
}

fn number<T: std::str::FromStr>(name: &str, value: OsString) -> Result<T, String> {
    let text = value.to_string_lossy();
    text.parse()
        .map_err(|_| format!("{name}: '{text}' is not a valid number\n\n{USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn reads_options_and_rejects_mistakes() {
        let args = parse(&["--clips", "1000", "--mute", "--plugin", "/a b.vst3"]).unwrap();
        assert_eq!((args.clips, args.mute, args.play), (1000, true, false));
        assert_eq!(args.plugin, Some("/a b.vst3".into()));
        assert!(parse(&["--clips"]).is_err());
        assert!(parse(&["--clips", "many"]).is_err());
        assert!(parse(&["--clips", "100000"]).is_ok());
        assert!(parse(&["--clips", "100001"]).is_err());
        assert!(parse(&["--nonsense"]).is_err());
    }
}
