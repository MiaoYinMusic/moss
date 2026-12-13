//! The audio thread's read-only view of a project.

use std::collections::HashMap;

use moss_model::{Bars, Bpm, ClipContent, Project, Ticks, TrackKind};

/// An immutable snapshot, compiled on the main thread after every edit and
/// swapped in whole, so the audio thread never sees a half-applied change.
#[derive(Clone, Debug, PartialEq)]
pub struct Schedule {
    pub(crate) bpm: Bpm,
    pub(crate) bars: Bars,
    /// Notes of every instrument track, sorted by start. All of them play
    /// through the one plugin chain this spike has. No two notes have the same
    /// start and key.
    pub(crate) notes: Vec<ScheduledNote>,
    pub(crate) tones: Vec<ToneTrack>,
}

/// A note in project time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScheduledNote {
    pub start: Ticks,
    pub end: Ticks,
    pub key: u8,
    pub velocity: f32,
}

/// An audio track: a sine of fixed pitch, sounding during each clip.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToneTrack {
    pub hz: f64,
    /// `(start, end)`, sorted by start. Clips may overlap.
    pub clips: Vec<(Ticks, Ticks)>,
}

/// A minor pentatonic, so any mix of tracks is consonant.
const TONE_HZ: [f64; 8] = [110.0, 130.81, 146.83, 164.81, 196.0, 220.0, 261.63, 293.66];

impl Schedule {
    pub fn compile(project: &Project) -> Self {
        let mut tones = Vec::new();
        let mut tone_index = HashMap::new();
        for track in project.tracks_in_order() {
            if track.kind == TrackKind::Audio {
                tone_index.insert(track.id, tones.len());
                tones.push(ToneTrack {
                    hz: TONE_HZ[tones.len() % TONE_HZ.len()],
                    clips: Vec::new(),
                });
            }
        }

        let mut notes = Vec::new();
        for clip in project.clips() {
            match &clip.content {
                ClipContent::Notes(clip_notes) => {
                    notes.extend(clip_notes.iter().filter_map(|note| {
                        // Notes are cut at the clip's edges.
                        let start = clip.start + note.start.max(0);
                        let end = (clip.start + note.start + note.length).min(clip.end());
                        (start < end && note.key < 128).then_some(ScheduledNote {
                            start,
                            end,
                            key: note.key,
                            velocity: f32::from(note.velocity.min(127)) / 127.0,
                        })
                    }));
                }
                ClipContent::Tone { .. } => {
                    if let Some(&i) = tone_index.get(&clip.track) {
                        tones[i].clips.push((clip.start, clip.end()));
                    }
                }
            }
        }
        notes.sort_by_key(|n| (n.start, n.key));
        // A key can only be struck once at a time. Overlapping clips may ask for
        // more, and the extra note-on would never be released.
        notes.dedup_by(|next, kept| {
            let same = (next.start, next.key) == (kept.start, kept.key);
            if same {
                kept.end = kept.end.max(next.end);
                kept.velocity = kept.velocity.max(next.velocity);
            }
            same
        });
        for track in &mut tones {
            track.clips.sort_unstable();
        }
        Self {
            bpm: project.bpm(),
            bars: project.bars().clone(),
            notes,
            tones,
        }
    }
}

#[cfg(test)]
mod tests {
    use moss_model::{Clip, ClipId, Command, Note, Track, TrackId};

    use super::*;

    const TRACK: TrackId = TrackId::from_raw(1);

    /// Schedules clips that all span 1000..1500, with notes given as
    /// `(start, length, velocity)`.
    fn compile_notes(clips: &[&[(Ticks, Ticks, u8)]]) -> Vec<ScheduledNote> {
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
        Schedule::compile(&project).notes
    }

    fn spans(notes: &[ScheduledNote]) -> Vec<(Ticks, Ticks)> {
        notes.iter().map(|n| (n.start, n.end)).collect()
    }

    #[test]
    fn notes_are_moved_to_project_time_and_cut_at_the_clip_end() {
        assert_eq!(
            spans(&compile_notes(&[&[
                (400, 300, 127),
                (0, 100, 127),
                (500, 10, 127)
            ]])),
            [(1_000, 1_100), (1_400, 1_500)]
        );
    }

    #[test]
    fn a_key_struck_twice_at_once_becomes_one_note() {
        let notes = compile_notes(&[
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
