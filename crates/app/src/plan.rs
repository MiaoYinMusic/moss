//! What the engine has to play for a project.
//!
//! A stand-in, until tracks have instruments and files of their own: the notes of
//! all instrument tracks play through one chain of plugins, and every audio track
//! is a sine.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};

use moss_engine::{Plan, PlanClip, PlanNote, PlanTrack, TrackKey};
use moss_model::{ClipContent, Project, TrackKind};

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
    let longest = project.clips().map(|clip| clip.length).max().unwrap_or(0);
    let longest = longest as f64 * seconds_per_tick + 1.0;

    let mut notes = Vec::new();
    let mut clips: HashMap<_, Vec<_>> = HashMap::new();
    let mut tones = HashMap::new();
    for track in project.tracks_in_order() {
        if track.kind == TrackKind::Audio {
            tones.insert(track.id, tone(tones.len() % TONE_HZ.len(), longest));
        }
    }
    for clip in project.clips() {
        match &clip.content {
            ClipContent::Notes(clip_notes) => {
                notes.extend(clip_notes.iter().filter_map(|note| {
                    // Notes are cut at the clip's edges.
                    let start = clip.start + note.start.max(0);
                    let end = (clip.start + note.start + note.length).min(clip.end());
                    (start < end).then_some(PlanNote {
                        start,
                        end,
                        key: note.key,
                        velocity: f32::from(note.velocity.min(127)) / 127.0,
                    })
                }));
            }
            ClipContent::Tone { .. } => {
                if let Some(samples) = tones.get(&clip.track) {
                    clips.entry(clip.track).or_default().push(PlanClip {
                        start: clip.start,
                        end: clip.end(),
                        samples: samples.clone(),
                        first_frame: 0,
                        gain: TONE_GAIN,
                        fade_in: (TONE_FADE_SECONDS * SAMPLE_RATE) as u32,
                        fade_out: (TONE_FADE_SECONDS * SAMPLE_RATE) as u32,
                    });
                }
            }
        }
    }

    let mut tracks = vec![PlanTrack {
        key: INSTRUMENTS,
        is_instrument: true,
        notes: PlanNote::sorted(notes),
        ..PlanTrack::default()
    }];
    tracks.extend(project.tracks_in_order().into_iter().filter_map(|track| {
        let mut clips = clips.remove(&track.id).unwrap_or_default();
        clips.sort_by_key(|clip| clip.start);
        (track.kind == TrackKind::Audio).then(|| PlanTrack {
            key: track.id.raw(),
            clips: clips.into(),
            ..PlanTrack::default()
        })
    }));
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

#[cfg(test)]
mod tests {
    use moss_model::{Clip, ClipId, Command, Note, Ticks, Track, TrackId};

    use super::*;

    const TRACK: TrackId = TrackId::from_raw(1);

    /// The notes of clips that all span 1000..1500, given as
    /// `(start, length, velocity)`.
    fn notes_of(clips: &[&[(Ticks, Ticks, u8)]]) -> Arc<[PlanNote]> {
        let mut project = Project::default();
        let mut commands = vec![Command::AddTrack(Track {
            id: TRACK,
            name: "synth".into(),
            kind: TrackKind::Instrument,
            order: 0,
        })];
        commands.extend(clips.iter().zip(2..).map(|(notes, id)| {
            let notes = notes.iter().map(|&(start, length, velocity)| Note {
                start,
                length,
                key: 60,
                velocity,
            });
            Command::AddClip(Clip {
                id: ClipId::from_raw(id),
                track: TRACK,
                start: 1_000,
                length: 500,
                content: ClipContent::Notes(notes.collect()),
            })
        }));
        project.apply(Command::Batch(commands)).unwrap();
        of_project(&project).tracks[0].notes.clone()
    }

    fn spans(notes: &[PlanNote]) -> Vec<(Ticks, Ticks)> {
        notes.iter().map(|n| (n.start, n.end)).collect()
    }

    #[test]
    fn notes_are_moved_to_project_time_and_cut_at_the_clip_end() {
        let notes = notes_of(&[&[(400, 300, 127), (0, 100, 127), (500, 10, 127)]]);
        assert_eq!(spans(&notes), [(1_000, 1_100), (1_400, 1_500)]);
    }

    #[test]
    fn a_key_struck_twice_at_once_becomes_one_note() {
        let notes = notes_of(&[
            &[(0, 100, 127), (200, 50, 90)],
            &[(0, 300, 64), (210, 50, 90)],
        ]);
        assert_eq!(
            spans(&notes),
            [(1_000, 1_300), (1_200, 1_250), (1_210, 1_260)]
        );
        assert_eq!(notes[0].velocity, 1.0);
    }
}
