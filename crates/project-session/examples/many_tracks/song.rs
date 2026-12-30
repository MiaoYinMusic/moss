//! A real song that is played, with as many tracks as asked for.

use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fmt, fs, path::PathBuf};

use moss_project_model::{NewNote, SlotId, TICKS_PER_QUARTER, TrackId, TrackKind};
use moss_project_session::{
    Keyboards, Output, Preferences, Profile, SAMPLE_RATE, Session, Setup, SlotStatus, SystemPlugins,
};

use crate::Percent;
use crate::cores::{Usage, Used};
use crate::devices::{Kind, Part, Parts};
use crate::search::{self, Start};

/// The most that the engine takes, without the main output.
pub const MOST: usize = moss_audio_engine::MAX_TRACKS - 1;
/// How often the app looks after a session.
const TICK: Duration = Duration::from_millis(10);
/// How often to ask for the load. At least once in every block, so that each one counts.
const LOOK: Duration = Duration::from_micros(500);
/// Playback runs for so long before anything counts.
const WARM_UP: Duration = Duration::from_secs(1);
/// How long the plug-ins may take to start.
const PATIENCE: Duration = Duration::from_secs(300);
/// What a search plays to see quickly whether a number is far off.
const GLANCE: Duration = Duration::from_secs(3);
/// Blocks of an engine without a sound card.
const OWN_BLOCK: u32 = 256;

const BEAT: i64 = TICKS_PER_QUARTER;
/// The usual tempo, 120.
pub const BEATS_PER_SECOND: f64 = 2.0;
/// The keys of a chord on this track. Each lasts most of a beat.
pub fn chord(track: usize) -> [u8; 4] {
    [0, 4, 7, 12].map(|key| 48 + (7 * track % 24) as u8 + key)
}

/// For all files of this process.
pub fn folder() -> PathBuf {
    env::temp_dir().join(format!("moss-many-tracks-{}", std::process::id()))
}

/// Removes the folder at the end, also after a panic.
pub struct RemoveFolder;

impl Drop for RemoveFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(folder());
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Clock {
    /// The audio thread of the system, muted.
    SoundCard,
    /// This thread, for computers without a sound card.
    Own,
}

pub struct Song {
    session: Session,
    parts: Parts,
    tracks: Vec<(TrackId, Vec<SlotId>)>,
    output: Vec<SlotId>,
    buffer: u32,
    clock: Clock,
    beats: i64,
    /// So many the system has noticed until now.
    overloads: u64,
    /// When the session wants to be looked after again.
    tick: Instant,
}

impl Song {
    /// An empty one, in which tracks can play at least for `longest`.
    pub fn new(parts: Parts, buffer: u32, longest: Duration, clock: Clock) -> Result<Self, String> {
        static NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = folder().join(number.to_string());
        fs::create_dir_all(&folder).map_err(text)?;
        let (profile, _) = Profile::open(&folder.join("profile")).map_err(text)?;
        profile.set_me("Measurement", None).map_err(text)?;
        let plugins = SystemPlugins::default();
        plugins.add(parts.plugins().iter().cloned());
        let setup = Setup {
            profile: Rc::new(profile),
            plugins: Rc::new(plugins),
            keyboards: Rc::new(Keyboards::none()),
            preferences: Preferences {
                buffer_frames: buffer,
                ..Preferences::default()
            },
            output: match clock {
                Clock::SoundCard => Output::Device { muted: true },
                Clock::Own => Output::Offline,
            },
            only_main: true,
        };
        let mut session = Session::create(&folder.join("Song.moss"), setup).map_err(text)?;
        if let Some(problem) = session.output_problem() {
            return Err(format!("{problem} --own-clock works without one."));
        }
        let output = session.output();
        let has = if clock == Clock::Own {
            OWN_BLOCK
        } else {
            output.buffer_frames
        };
        if has != buffer || output.device_rate != SAMPLE_RATE {
            return Err(format!(
                "This output has other blocks or another rate: {output}"
            ));
        }
        let longest = (longest.max(GLANCE) + 3 * WARM_UP).as_secs_f64();
        let on_output = parts.of_output().iter().map(|plugin| {
            session.insert_plugin(TrackId::OUTPUT, SystemPlugins::describe(plugin), None)
        });
        let on_output = on_output.collect::<Result<_, _>>().map_err(text)?;
        Ok(Self {
            session,
            parts,
            tracks: Vec::new(),
            output: on_output,
            buffer,
            clock,
            beats: (longest * BEATS_PER_SECOND).ceil() as i64,
            overloads: 0,
            tick: Instant::now(),
        })
    }

    pub fn kind(&self) -> Kind {
        self.parts.kind
    }

    pub fn buffer(&self) -> u32 {
        self.buffer
    }

    pub fn tracks(&self) -> usize {
        self.tracks.len()
    }

    /// How many plug-ins run in processes of their own with so many tracks.
    pub fn processes(&self, tracks: usize) -> usize {
        let parts = (0..tracks).flat_map(|track| self.parts.of_track(track));
        let plugins = parts.filter(|part| matches!(part, Part::Plugin(_)));
        plugins.count() + self.output.len()
    }

    /// Adds or deletes tracks, and waits until all devices are ready.
    pub fn resize(&mut self, tracks: usize) -> Result<(), String> {
        if tracks > MOST {
            return Err(format!("Moss plays at most {MOST} tracks."));
        }
        while self.tracks() < tracks {
            self.add_track()?;
        }
        let gone: Vec<_> = self
            .tracks
            .drain(tracks..)
            .map(|(track, _)| track)
            .collect();
        if !gone.is_empty() {
            self.session
                .edit(|editor| editor.delete_tracks(&gone))
                .map_err(text)?;
        }
        let begin = Instant::now();
        while !self.is_ready()? {
            if begin.elapsed() > PATIENCE {
                return Err("The plug-ins do not get ready.".into());
            }
            self.pass(&mut |_| ());
        }
        // What was started or stopped has some work left.
        let rest = Instant::now() + WARM_UP;
        while Instant::now() < rest {
            self.pass(&mut |_| ());
        }
        Ok(())
    }

    fn add_track(&mut self) -> Result<(), String> {
        let number = self.tracks();
        let beats = self.beats;
        let first = self.kind().sixteenth(number) as i64 * BEAT / 4;
        let session = &mut self.session;
        let track = session.edit(|editor| {
            let track = editor.add_track(TrackKind::Instrument, "", None)?;
            let region = editor.add_midi_clip(track, 0, beats * BEAT, "")?;
            let source = editor.project().clip(region).expect("just made").source;
            let notes = (0..beats).flat_map(|beat| {
                chord(number).map(|key| NewNote {
                    hold: Default::default(),
                    start: first + beat * BEAT,
                    length: BEAT * 9 / 10,
                    key,
                    velocity: 90,
                })
            });
            editor.add_notes(source, &notes.collect::<Vec<_>>())?;
            Ok::<_, moss_project_model::EditError>(track)
        });
        let track = track.map_err(text)?;
        let slots = self
            .parts
            .of_track(number)
            .into_iter()
            .map(|part| match part {
                Part::Plugin(plugin) => {
                    session.insert_plugin(track, SystemPlugins::describe(&plugin), None)
                }
                Part::Instrument(kind) => session.insert_instrument(track, kind),
                Part::Effect(effect) => session.insert_effect(track, effect, None),
            });
        let slots = slots.collect::<Result<_, _>>().map_err(text)?;
        self.tracks.push((track, slots));
        Ok(())
    }

    fn is_ready(&self) -> Result<bool, String> {
        let on_tracks = self.tracks.iter().flat_map(|(_, slots)| slots);
        for slot in on_tracks.chain(&self.output) {
            match self.session.slot_state(*slot).status {
                // It was late in the last run.
                SlotStatus::Ready | SlotStatus::Late => {}
                SlotStatus::Loading => return Ok(false),
                other => return Err(format!("A plug-in does not run: {other:?}")),
            }
            // The song gets the first settings of a plug-in a little later.
            let slot = self.session.project().slot(*slot);
            if slot.is_some_and(|slot| slot.device.plugin().is_some() && slot.state.is_none()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Lets a moment pass, and tells `heard` the load of each block in it.
    fn pass(&mut self, heard: &mut impl FnMut(f32)) {
        match self.clock {
            Clock::SoundCard => thread::sleep(LOOK),
            Clock::Own => {
                let block = Duration::from_secs_f64(f64::from(OWN_BLOCK) / SAMPLE_RATE);
                let begin = Instant::now();
                // A little less than a block is one block.
                self.session.advance(block.mul_f64(0.9));
                self.look_after();
                thread::sleep(block.saturating_sub(begin.elapsed()));
            }
        }
        let meters = self.session.take_meters();
        self.overloads = meters.underruns;
        if meters.load > 0.0 {
            heard(meters.load);
        }
        self.look_after();
    }

    fn look_after(&mut self) {
        if Instant::now() >= self.tick {
            self.session.tick();
            self.tick = Instant::now() + TICK;
        }
    }

    fn faults(&self) -> Faults {
        let mut faults = Faults {
            overloads: self.overloads,
            ..Faults::default()
        };
        for timing in self.session.plugin_timings() {
            faults.late += timing.silent;
            faults.finished_late += timing.finished_late;
            faults.lateness += timing.lateness;
        }
        faults
    }

    /// Plays from the beginning for so long, or until the first fault.
    pub fn play(&mut self, time: Duration, stop_at_fault: bool) -> Result<Run, String> {
        self.session.play_from(0);
        let begin = Instant::now() + WARM_UP;
        while Instant::now() < begin {
            self.pass(&mut |_| ());
        }
        let (before, usage) = (self.faults(), Usage::now());
        let begin = Instant::now();
        let mut loads = Vec::new();
        let mut faults = Faults::default();
        let mut next = begin;
        while begin.elapsed() < time {
            self.pass(&mut |load| loads.push(load));
            if Instant::now() >= next {
                // Without an output nothing is late any more, and what was heard before looks good.
                if let Some(problem) = self.session.output_problem() {
                    return Err(problem.to_owned());
                }
                faults = self.faults().since(&before);
                next += TICK;
            }
            let too_long = loads.last().is_some_and(|load| *load >= 1.0);
            if stop_at_fault && (too_long || !faults.is_empty()) {
                break;
            }
        }
        let used = Usage::now().since(&usage);
        faults = self.faults().since(&before);
        self.session.stop();
        // The counters of a plug-in that has crashed are gone.
        self.is_ready()?;
        loads.sort_by(f32::total_cmp);
        Ok(Run {
            block: Duration::from_secs_f64(f64::from(self.buffer) / SAMPLE_RATE),
            loads,
            faults,
            used,
        })
    }

    /// How many tracks play for so long without a fault, and how that went.
    pub fn most(&mut self, start: &Start, time: Duration) -> Result<(usize, Run), String> {
        let mut tracks = search::most(start, MOST, |tracks| {
            self.resize(tracks)?;
            // Once can be chance, and the search would end far too low.
            Ok(self.play(GLANCE, true)?.is_good() || self.play(GLANCE, true)?.is_good())
        })?;
        tracks = tracks.max(1);
        loop {
            self.resize(tracks)?;
            let run = self.play(time, true)?;
            eprintln!("{} tracks: {run}", self.tracks());
            if run.is_good() {
                return Ok((tracks, run));
            }
            if tracks == 1 {
                // The line then tells what is wrong with one.
                return Ok((0, run));
            }
            tracks -= search::precision(tracks);
        }
    }
}

fn text(error: impl fmt::Display) -> String {
    error.to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Faults {
    /// Blocks of plug-ins that nobody heard, because they were not done in time.
    late: u64,
    /// Those that were done after all, and how long after their deadline in total.
    finished_late: u64,
    lateness: Duration,
    /// What the system noticed itself.
    overloads: u64,
}

impl Faults {
    fn since(&self, before: &Self) -> Self {
        Self {
            // The counters of a plug-in go with it, but none goes during a run.
            late: self.late.saturating_sub(before.late),
            finished_late: self.finished_late.saturating_sub(before.finished_late),
            lateness: self.lateness.saturating_sub(before.lateness),
            overloads: self.overloads.saturating_sub(before.overloads),
        }
    }

    fn is_empty(&self) -> bool {
        self.late == 0 && self.overloads == 0
    }
}

/// How a stretch of playback went.
pub struct Run {
    block: Duration,
    /// The part of its time that each callback took, waiting included, rising.
    loads: Vec<f32>,
    faults: Faults,
    used: Option<Used>,
}

impl Run {
    pub const COLUMNS: usize = 13;

    pub fn is_good(&self) -> bool {
        self.faults.is_empty() && self.loads.last().is_some_and(|most| *most < 1.0)
    }

    #[cfg(test)]
    pub fn blocks(&self) -> usize {
        self.loads.len()
    }

    #[cfg(test)]
    pub fn middle_load(&self) -> f32 {
        self.load_at(0.5)
    }

    fn load_at(&self, share: f64) -> f32 {
        let last = self.loads.len().saturating_sub(1);
        let load = self.loads.get((last as f64 * share) as usize);
        load.copied().unwrap_or_default()
    }
}

/// The columns of the table, see `scripts/bench-tracks.sh`.
impl fmt::Display for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let of_core = |time: Duration, used: &Used| time.as_secs_f64() / used.time.as_secs_f64();
        let used = self.used.as_ref();
        let in_callback = self.loads.iter().map(|load| f64::from(*load)).sum::<f64>()
            / self.loads.len().max(1) as f64;
        let audio = used.map(|used| of_core(used.audio_thread, used));
        for (i, share) in [
            used.map(|used| used.fast_cores),
            used.map(|used| used.slow_cores),
            used.map(|used| used.on_fast_cores),
            Some(f64::from(self.load_at(0.5))),
            Some(f64::from(self.load_at(1.0))),
            audio,
            audio.map(|audio| (in_callback - audio).max(0.0)),
        ]
        .into_iter()
        .enumerate()
        {
            let tab = if i == 0 { "" } else { "\t" };
            write!(f, "{tab}{}", Percent(share))?;
        }
        let late = &self.faults;
        let each = late.lateness.checked_div(late.finished_late as u32);
        let each = each.map_or("-".into(), |time| time.as_micros().to_string());
        let too_long = self.loads.iter().filter(|load| **load >= 1.0).count();
        write!(
            f,
            "\t{}\t{each}\t{}\t{too_long}\t{}\t{}",
            late.late,
            late.overloads,
            (self.block.mul_f64(self.loads.len() as f64))
                .as_secs_f64()
                .round(),
            Percent(used.map(|used| used.others)),
        )
    }
}
