//! What this computer could do at best: the same devices, all in this process, on a few threads
//! that take the next track as soon as they are done with one. No hand-over to other
//! processes, no mixer and no song around them.

use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, MAX_BLOCK, NoteEvent, NoteKind, Transport,
};
use moss_plugin_host::make_realtime;
use moss_project_session::SAMPLE_RATE;

use crate::Options;
use crate::devices::{Kind, Parts};
use crate::search::{self, Start};
use crate::song::{BEATS_PER_SECOND, chord};

/// Far more than any computer plays, so that the search ends.
const MOST: usize = 4096;
const GLANCE: Duration = Duration::from_secs(2);

/// The devices of one track, one behind the other.
struct Strip {
    number: usize,
    devices: Vec<Box<dyn AudioProcessor>>,
    sound: [Vec<f32>; 2],
}

impl Strip {
    fn load(parts: &Parts, number: usize, buffer: u32) -> Result<Self, String> {
        let devices = parts.of_track(number).into_iter();
        Ok(Self::new(
            number,
            devices
                .map(|part| part.load(buffer))
                .collect::<Result<_, _>>()?,
            buffer,
        ))
    }

    fn new(number: usize, devices: Vec<Box<dyn AudioProcessor>>, buffer: u32) -> Self {
        Self {
            number,
            devices,
            sound: [(); 2].map(|()| vec![0.0; buffer as usize]),
        }
    }

    /// Plays the callback with this number, in blocks as the engine makes them.
    fn play(&mut self, callback: usize, deadline: Instant) {
        let mut start = callback * self.sound[0].len();
        let [left, right] = &mut self.sound;
        for (left, right) in left.chunks_mut(MAX_BLOCK).zip(right.chunks_mut(MAX_BLOCK)) {
            let notes = notes_in(self.number, start..start + left.len());
            let transport = transport_at(start);
            left.fill(0.0);
            right.fill(0.0);
            let _guard = AudioThreadGuard::enter();
            for (i, device) in self.devices.iter_mut().enumerate() {
                let notes = if i == 0 { &notes[..] } else { &[] };
                device.process(&transport, notes, deadline, left, right);
            }
            start += left.len();
        }
    }
}

const FRAMES_PER_BEAT: usize = (SAMPLE_RATE / BEATS_PER_SECOND) as usize;

/// As in the song: a chord on every beat, which ends shortly before the next one.
fn notes_in(track: usize, frames: Range<usize>) -> Vec<NoteEvent> {
    let events = [
        (0, NoteKind::On { velocity: 0.7 }),
        (FRAMES_PER_BEAT * 9 / 10, NoteKind::Off),
    ];
    let events = events.into_iter().filter_map(|(in_beat, kind)| {
        let beats = (frames.start + FRAMES_PER_BEAT - 1 - in_beat) / FRAMES_PER_BEAT;
        let at = beats * FRAMES_PER_BEAT + in_beat;
        frames
            .contains(&at)
            .then(|| ((at - frames.start) as u32, kind))
    });
    let notes =
        events.flat_map(|(offset, kind)| chord(track).map(|key| NoteEvent { offset, key, kind }));
    notes.collect()
}

fn transport_at(frame: usize) -> Transport {
    let beats = frame as f64 / FRAMES_PER_BEAT as f64;
    let bar = (beats / 4.0).floor();
    Transport {
        playing: true,
        bpm: 60.0 * BEATS_PER_SECOND,
        position_beats: beats,
        time_signature: (4, 4),
        bar_start_beats: 4.0 * bar,
        bar: bar as i32,
        position_samples: frame as i64,
        continuous_samples: frame as i64,
        loop_beats: None,
    }
}

fn length_of(buffer: u32) -> Duration {
    Duration::from_secs_f64(f64::from(buffer) / SAMPLE_RATE)
}

/// Whether so many threads get these strips done in this `share` of every block.
fn plays(strips: &[Mutex<Strip>], threads: usize, buffer: u32, time: Duration, share: f64) -> bool {
    let length = length_of(buffer);
    let blocks = (time.as_secs_f64() / length.as_secs_f64()) as usize;
    // The next strip of each block that nobody has taken yet.
    let next: Vec<_> = (0..blocks).map(|_| AtomicUsize::new(0)).collect();
    let is_late = AtomicBool::new(false);
    let begin = Instant::now() + Duration::from_millis(50);
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                make_realtime(length);
                for (block, next) in next.iter().enumerate() {
                    let start = begin + length.mul_f64(block as f64);
                    let deadline = start + length.mul_f64(share);
                    thread::sleep(start.saturating_duration_since(Instant::now()));
                    let mut has_worked = false;
                    while let Some(strip) = strips.get(next.fetch_add(1, Relaxed)) {
                        has_worked = true;
                        strip.lock().expect("nothing panics").play(block, deadline);
                    }
                    // The first blocks of a device can take longer.
                    let counts = start > begin + Duration::from_millis(500);
                    if counts && has_worked && Instant::now() > deadline {
                        is_late.store(true, Relaxed);
                    }
                    if is_late.load(Relaxed) {
                        return;
                    }
                }
            });
        }
    });
    !is_late.into_inner()
}

/// For a thread on each core, and for only as many as there are fast cores: macOS keeps urgent
/// threads that have much to do on the fast ones, where they get into each other's way.
pub fn most(options: &Options, parts: &Parts, buffer: u32) -> Result<(), String> {
    if matches!(parts.kind, Kind::Apple | Kind::Mixed) {
        return Err("A process with more than 64 of Apple's instruments crashes.".into());
    }
    let all = thread::available_parallelism().map_or(1, usize::from);
    let fast = crate::cores::slow_cores().map(|slow| all - slow);
    let mut strips = Vec::new();
    for threads in fast.into_iter().chain([all]) {
        let found = most_with(options, parts, &mut strips, threads, buffer)?;
        let middle = found[found.len() / 2];
        let found: Vec<_> = found.iter().map(usize::to_string).collect();
        let what = match options.share {
            1.0 => "bound".into(),
            share => format!("bound {:.0}", 100.0 * share),
        };
        let place = format!("{threads} threads");
        crate::print_short_row(&what, parts, buffer, &place, middle, &found.join(","));
    }
    Ok(())
}

/// The results of all rounds, the smallest first.
fn most_with(
    options: &Options,
    parts: &Parts,
    strips: &mut Vec<Mutex<Strip>>,
    threads: usize,
    buffer: u32,
) -> Result<Vec<usize>, String> {
    let mut found: Vec<usize> = Vec::new();
    for _ in 0..options.rounds {
        let start = Start::after(found.last().copied(), options.first);
        let mut play = |tracks: usize, time| {
            while strips.len() < tracks {
                strips.push(Mutex::new(Strip::load(parts, strips.len(), buffer)?));
            }
            let plays = plays(&strips[..tracks], threads, buffer, time, options.share);
            eprintln!("{threads} threads, {tracks} tracks: {plays}");
            Ok::<_, String>(plays)
        };
        let mut tracks = search::most(&start, MOST, |tracks| {
            Ok(play(tracks, GLANCE)? || play(tracks, GLANCE)?)
        })?;
        while tracks > 0 && !play(tracks, options.seconds)? {
            tracks -= search::precision(tracks);
        }
        found.push(tracks);
    }
    found.sort();
    Ok(found)
}

/// How many percent of a fast core one track needs. Two tracks, because they can differ.
pub fn cost(parts: &Parts, buffer: u32) -> Result<f64, String> {
    let mut seconds = 0.0;
    for number in 0..2 {
        seconds += time_of(Strip::load(parts, number, buffer)?, buffer);
    }
    Ok(100.0 * seconds / 2.0 / length_of(buffer).as_secs_f64())
}

pub fn time_of_block(devices: Vec<Box<dyn AudioProcessor>>, buffer: u32) -> f64 {
    time_of(Strip::new(0, devices, buffer), buffer)
}

/// The time of a block in seconds on a fast core. macOS moves a thread there, and to its full
/// speed, only if it has much to do, so this one hardly pauses. The faster blocks count, because
/// what else runs here can only make it slower.
fn time_of(mut strip: Strip, buffer: u32) -> f64 {
    const PAUSE: Duration = Duration::from_millis(1);
    let length = length_of(buffer);
    let measure = move || {
        make_realtime(length);
        let mut times = Vec::new();
        let begin = Instant::now();
        let mut rested = begin;
        while begin.elapsed() < Duration::from_secs(3) {
            let start = Instant::now();
            strip.play(times.len(), start + length);
            times.push(start.elapsed());
            if rested.elapsed() > 20 * PAUSE {
                thread::sleep(PAUSE);
                rested = Instant::now();
            }
        }
        times.sort();
        times[times.len() / 4].as_secs_f64()
    };
    thread::scope(|scope| scope.spawn(measure).join().expect("it does not panic"))
}

#[test]
fn every_beat_starts_and_ends_one_chord() {
    let mut events = Vec::new();
    for start in (0..2 * FRAMES_PER_BEAT).step_by(256) {
        let notes = notes_in(0, start..start + 256);
        events.extend(
            notes
                .iter()
                .map(|note| (start + note.offset as usize, note.kind)),
        );
    }
    // The last block reaches beyond the two beats.
    events.retain(|(at, _)| *at < 2 * FRAMES_PER_BEAT);
    let on = events
        .iter()
        .filter(|(_, kind)| matches!(kind, NoteKind::On { .. }));
    let on: Vec<_> = on.map(|(at, _)| *at).collect();
    assert_eq!(on, [0, 0, 0, 0, 24000, 24000, 24000, 24000]);
    let off = events.iter().filter(|(_, kind)| *kind == NoteKind::Off);
    let off: Vec<_> = off.map(|(at, _)| *at).collect();
    assert_eq!(
        off,
        [21600, 21600, 21600, 21600, 45600, 45600, 45600, 45600]
    );
}
