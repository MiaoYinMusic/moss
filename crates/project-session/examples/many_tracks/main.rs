//! How many tracks and plug-ins play without a drop-out on this computer.
//!
//! `scripts/bench-tracks.sh` calls it and says what its numbers mean. It opens a real project
//! with its plug-in processes and plays it, muted, on the sound card. Then it adds tracks until
//! a plug-in or the audio thread is late.
//!
//! ```sh
//! cargo build --release -p moss-project-session --example many_tracks
//! cargo build --release -p moss-plugin-host --example clap_fixture
//! tool=target/release/examples/many_tracks
//! $tool --steps "$($tool steps)" most load:3 256
//! ```

#[cfg_attr(not(target_os = "macos"), path = "cores_elsewhere.rs")]
mod cores;
mod cost;
mod devices;
mod search;
mod song;

use std::time::Duration;
use std::{env, fmt};

use devices::{Kind, Parts};
use search::Start;
use song::{Clock, Run, Song};

const USAGE: &str = "usage: many_tracks [options] COMMAND KIND BUFFER [TRACKS]
  most     finds how many tracks play, with Moss
  at       plays TRACKS tracks and tells how it went
  fill     how many tracks would fill all fast cores with their devices alone
many_tracks steps: finds the number for --steps
KIND: empty, load:PERCENT, load:PERCENTxPLUGINS, apple, moss, or song
BUFFER: frames
options:
  --seconds N   how long it has to play without a fault (30)
  --rounds N    how often to search; the middle result counts (3)
  --first N     where to begin (24)
  --steps N     the work that is one percent of a fast core, for the kinds with a load
  --behind      as if another app were in front
  --own-clock   a clock of its own instead of the sound card. Blocks have 256 frames then";

/// What the command line says.
struct Options {
    is_behind: bool,
    seconds: Duration,
    rounds: usize,
    first: usize,
    steps: Option<usize>,
    clock: Clock,
    words: Vec<String>,
}

impl Options {
    fn parse(arguments: impl Iterator<Item = String>) -> Option<Self> {
        let mut options = Self {
            seconds: Duration::from_secs(30),
            rounds: 3,
            first: 24,
            steps: None,
            clock: Clock::SoundCard,
            is_behind: false,
            words: Vec::new(),
        };
        let mut arguments = arguments.peekable();
        while let Some(argument) = arguments.next() {
            let mut count = || arguments.next()?.parse().ok().filter(|n: &usize| *n > 0);
            match argument.as_str() {
                "--rounds" => options.rounds = count()?,
                "--first" => options.first = count()?,
                "--steps" => options.steps = Some(count()?),
                "--seconds" => {
                    let time = Duration::try_from_secs_f64(arguments.next()?.parse().ok()?);
                    options.seconds = time.ok().filter(|time| !time.is_zero())?;
                }
                "--own-clock" => options.clock = Clock::Own,
                "--behind" => options.is_behind = true,
                flag if flag.starts_with('-') => return None,
                _ => options.words.push(argument),
            }
        }
        Some(options)
    }
}

fn main() {
    // Plug-ins run in processes that start this same program.
    moss_plugin_host::run_child_if_requested();
    moss_plugin_host::raise_file_limit();
    let folder = song::RemoveFolder;
    let result = match Options::parse(env::args().skip(1)) {
        Some(options) => run(&options),
        None => Err(USAGE.to_owned()),
    };
    if let Err(error) = &result {
        eprintln!("{error}");
    }
    drop(folder);
    // Plug-ins that were loaded into this process are never closed, and some would crash now.
    std::process::exit(result.is_err().into())
}

fn run(options: &Options) -> Result<(), String> {
    cores::pretend_to_be_an_app(options.is_behind);
    let words: Vec<_> = options.words.iter().map(String::as_str).collect();
    let (command, kind, buffer, tracks) = match words[..] {
        ["steps"] => {
            println!("{}", devices::steps_for_one_percent()?);
            return Ok(());
        }
        [command, kind, buffer] => (command, kind, buffer, None),
        [command @ "at", kind, buffer, tracks] => (command, kind, buffer, tracks.parse().ok()),
        _ => return Err(USAGE.to_owned()),
    };
    let kind: Kind = kind.parse()?;
    let buffer: u32 = buffer.parse().map_err(|_| USAGE)?;
    let steps = match options.steps {
        _ if !kind.has_load() => 0,
        Some(steps) => steps,
        None => return Err("A load needs --steps, see the command `steps`.".into()),
    };
    let parts = Parts::find(kind, steps)?;
    let song = || Song::new(parts.clone(), buffer, options.seconds, options.clock);
    match command {
        "most" => most(options, song()?),
        "at" => {
            let mut song = song()?;
            song.resize(tracks.ok_or(USAGE)?)?;
            let run = song.play(options.seconds, false)?;
            print_row(options, "at", &song, &[song.tracks()], &run);
            Ok(())
        }
        "fill" => {
            let cost = cost::of_track(&parts, buffer)?;
            let all = std::thread::available_parallelism().map_or(1, usize::from);
            let fast = all - cores::slow_cores().unwrap_or(0);
            let rest = "\t-".repeat(Run::COLUMNS + 1);
            let tracks = (100.0 * fast as f64 / cost) as usize;
            println!("fill\t{kind}\t{buffer}\t-\t{tracks}\t{cost:.2} % each{rest}");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// Searches as often as `options` say, and prints the middle result.
fn most(options: &Options, mut song: Song) -> Result<(), String> {
    let mut found: Vec<(usize, Run)> = Vec::new();
    for _ in 0..options.rounds {
        let last = found.last().map(|(tracks, _)| *tracks);
        found.push(song.most(&Start::after(last, options.first), options.seconds)?);
    }
    found.sort_by_key(|(tracks, _)| *tracks);
    let all: Vec<_> = found.iter().map(|(tracks, _)| *tracks).collect();
    let (tracks, run) = found.swap_remove(found.len() / 2);
    print_row(options, "most", &song, &all, &run);
    // What goes wrong first, a little above.
    song.resize((tracks + (tracks / 8).max(1)).min(song::MOST))?;
    let above = song.play(options.seconds.min(Duration::from_secs(10)), false)?;
    print_row(options, "above", &song, &[song.tracks()], &above);
    Ok(())
}

fn print_row(options: &Options, what: &str, song: &Song, tracks: &[usize], run: &Run) {
    let place = if options.is_behind { "behind" } else { "front" };
    let middle = tracks[tracks.len() / 2];
    let all: Vec<_> = tracks.iter().map(usize::to_string).collect();
    println!(
        "{what}\t{}\t{}\t{place}\t{middle}\t{}\t{}\t{run}",
        song.kind(),
        song.buffer(),
        all.join(","),
        song.processes(middle),
    );
}

/// A number, or a dash if this system does not tell it.
struct Percent(Option<f64>);

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(share) => write!(f, "{:.0}", 100.0 * share),
            None => f.write_str("-"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_that_makes_no_sense_is_refused() {
        let parse = |text: &str| Options::parse(text.split(' ').map(str::to_owned));
        for text in [
            "--rounds 0.5",
            "--rounds 0",
            "--first -1",
            "--steps many",
            "--seconds",
            "--seconds 0",
            "--seconds inf",
            "--seconds NaN",
        ] {
            assert!(parse(text).is_none(), "{text}");
        }
        let options = parse("--seconds 0.5 --rounds 2 --first 8 --steps 700 most empty 128");
        let options = options.unwrap();
        assert_eq!(options.seconds, Duration::from_millis(500));
        assert_eq!((options.rounds, options.first), (2, 8));
        assert_eq!(options.steps, Some(700));
        assert_eq!(options.words, ["most", "empty", "128"]);
    }

    #[test]
    fn it_plays_and_measures_without_a_sound_card() {
        let _folder = song::RemoveFolder;
        let kind = "moss".parse().unwrap();
        let parts = Parts::find(kind, 0).unwrap();
        let second = Duration::from_secs(1);
        let mut song = Song::new(parts, 256, second, Clock::Own).unwrap();
        song.resize(2).unwrap();
        let run = song.play(second / 4, false).unwrap();
        assert!((1..=50).contains(&run.blocks()), "{run}");
        assert!(run.middle_load() > 0.0, "{run}");
        song.resize(1).unwrap();
        assert_eq!(song.tracks(), 1);
        // The engine would leave out the last one, and the numbers would be those of fewer.
        assert!(song.resize(song::MOST + 1).is_err());
        assert_eq!(song.tracks(), 1);
    }
}
