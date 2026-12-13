//! What the engine has to play for a project.
//!
//! A stand-in, until tracks have instruments and files of their own: the notes of
//! all instrument tracks play through one chain of plugins, and every audio track
//! is a sine.

use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};

use moss_engine::{Plan, PlanClip, PlanNote, PlanTrack, TrackKey};
use moss_model::{Project, TrackKind};

/// The rate at which everything is rendered.
pub const SAMPLE_RATE: f64 = 48_000.0;
/// The track that has the notes of all instrument tracks.
pub const INSTRUMENTS: TrackKey = 0;

/// A minor pentatonic, so any mix of tracks is consonant.
const TONE_HZ: [f64; 8] = [110.0, 130.81, 146.83, 164.81, 196.0, 220.0, 261.63, 293.66];
const TONE_GAIN: f32 = 0.04;
const TONE_FADE_SECONDS: f64 = 0.005;

pub fn of_project(project: &Project) -> Plan {
    let seconds_per_tick = project.bpm().samples_per_tick(SAMPLE_RATE) / SAMPLE_RATE;
    let longest = project.clips().map(|clip| clip.repeats_until - clip.start);
    let longest = longest.max().unwrap_or(0) as f64 * seconds_per_tick + 1.0;

    let mut notes = Vec::new();
    let mut audio_tracks = Vec::new();
    for track in project.tracks_in_order() {
        match track.kind {
            TrackKind::Instrument => {
                let performance = project.performance(track.id);
                notes.extend(performance.notes.iter().map(|note| PlanNote {
                    start: note.start,
                    end: note.end,
                    key: note.key,
                    velocity: f32::from(note.velocity.min(127)) / 127.0,
                }));
            }
            TrackKind::Audio => {
                let tone = tone(audio_tracks.len() % TONE_HZ.len(), longest);
                let spans = project.audio_spans(track.id);
                let clips = spans.iter().map(|span| PlanClip {
                    start: span.start,
                    end: span.end,
                    samples: tone.clone(),
                    first_frame: 0,
                    gain: TONE_GAIN,
                    fade_in: (TONE_FADE_SECONDS * SAMPLE_RATE) as u32,
                    fade_out: (TONE_FADE_SECONDS * SAMPLE_RATE) as u32,
                });
                audio_tracks.push(PlanTrack {
                    key: track.id.raw(),
                    clips: clips.collect(),
                    ..PlanTrack::default()
                });
            }
        }
    }

    let mut tracks = vec![PlanTrack {
        key: INSTRUMENTS,
        is_instrument: true,
        notes: PlanNote::sorted(notes),
        ..PlanTrack::default()
    }];
    tracks.extend(audio_tracks);
    Plan {
        bpm: project.bpm(),
        bars: project.bars().clone(),
        tracks,
        ..Plan::default()
    }
}

/// A sine of at least `seconds`. The same one each time, as long as it is enough.
fn tone(index: usize, seconds: f64) -> Arc<[f32]> {
    static TONES: Mutex<[Option<Arc<[f32]>>; TONE_HZ.len()]> =
        Mutex::new([const { None }; TONE_HZ.len()]);
    // Nothing that runs while it is locked leaves a half-made tone behind.
    let mut tones = TONES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let frames = (seconds * SAMPLE_RATE) as usize;
    if let Some(tone) = &tones[index]
        && tone.len() / 2 >= frames
    {
        return tone.clone();
    }
    let step = TONE_HZ[index] / SAMPLE_RATE * TAU;
    let new: Arc<[f32]> = (0..frames.next_power_of_two() * 2)
        .map(|sample| ((sample / 2) as f64 * step).sin() as f32)
        .collect();
    tones[index] = Some(new.clone());
    new
}
