//! Deterministic synthetic projects for rendering and playback tests.

use crate::project::value::{Birth, RecordingBirth};
use crate::{
    ChangeKind, ClipId, Clock, Editor, Field, FileHash, Person, PersonId, Placement, Project,
    SAMPLE_RATE, SourceId, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks, TrackId, TrackKind, Value,
};

pub const TRACK_COUNT: usize = 8;

const NAMES: [&str; TRACK_COUNT] = [
    "Synth", "Drums", "Bass", "Guitar", "Keys", "Strings", "Vocals", "FX",
];

/// i, VI, III, VII in A minor: root-position triads plus the octave.
const CHORDS: [[u8; 4]; 4] = [
    [57, 60, 64, 69],
    [53, 57, 60, 65],
    [48, 52, 55, 60],
    [55, 59, 62, 67],
];

/// With more clips, the tracks might grow past the latest allowed time.
pub const MAX_CLIPS: usize = 100_000;

/// An editor with the same content as [`project`], to try edits on. The content
/// cannot be undone.
///
/// Track `i` has the id `1 + i`, clip `n` the id `0x1000 + n`.
pub fn editor(clip_count: usize, seed: u64) -> Editor {
    let me = Person {
        id: PersonId::from_raw(0xDE30),
        name: "Demo".to_owned(),
        colour: None,
    };
    let mut editor = Editor::with_session(me, 0xDE30, Clock::system());
    fill(&mut editor, clip_count, seed);
    editor
}

/// Eight tracks sharing `clip_count` clips of random position and length.
/// Track one is the instrument track. The same arguments give the same project.
///
/// The recordings have no files. The first eight bytes of a file's hash are a
/// random number, from which the app can make up a waveform.
///
/// `clip_count` must not exceed [`MAX_CLIPS`].
pub fn project(clip_count: usize, seed: u64) -> Project {
    editor(clip_count, seed).project().clone()
}

fn fill(editor: &mut Editor, clip_count: usize, seed: u64) {
    let mut rng = SplitMix64(seed);
    let result = editor.edit(ChangeKind::Automatic, "New Project", |editor| {
        for (i, name) in NAMES.iter().enumerate() {
            let kind = match i {
                0 => TrackKind::Instrument,
                _ => TrackKind::Audio,
            };
            editor.put(track_id(i), Field::BIRTH, Birth::Track(kind));
            editor.put(track_id(i), Field::NAME, *name);
            editor.put(track_id(i), Field::ORDER, (i as i64) << 32);
        }

        let mut cursors = [0 as Ticks; TRACK_COUNT];
        for n in 0..clip_count {
            let t = n % TRACK_COUNT;
            // The first clip of each track starts near bar one, so that pressing
            // play is audible straight away.
            let gap = match cursors[t] {
                0 => 0,
                _ => rng.below(5) as Ticks * TICKS_PER_QUARTER,
            };
            let length = (1 + rng.below(8) as Ticks) * TICKS_PER_QUARTER * 2;
            let start = cursors[t] + gap;
            cursors[t] = start + length;

            let source = SourceId::from_raw(SOURCES + n as u128);
            let clip = ClipId::from_raw(0x1000 + n as u128);
            match t {
                0 => {
                    let birth = Birth::Midi {
                        copied_from: None,
                        signature: (4, 4),
                    };
                    editor.put(source, Field::BIRTH, birth);
                    editor.put(source, Field::LENGTH, length);
                    add_arpeggio(editor, source, start, length);
                }
                _ => {
                    let bpm = editor.project.bpm();
                    let mut file = [0; 32];
                    file[..8].copy_from_slice(&rng.next().to_le_bytes());
                    let birth = Birth::Recording(Box::new(RecordingBirth {
                        file: FileHash(file),
                        frames: (length as f64 * bpm.samples_per_tick(SAMPLE_RATE)) as u64,
                        beat_zero: 0,
                        bpm: bpm.get(),
                        author: editor.me,
                    }));
                    editor.put(source, Field::BIRTH, birth);
                    editor.put(clip, Field::FOLLOW_TEMPO, true);
                }
            }
            let placement = Placement {
                track: track_id(t),
                sound_from: track_id(t),
                source_tick: 0,
                at: start,
                layer: 0,
            };
            editor.put(clip, Field::BIRTH, Birth::Clip);
            editor.put(clip, Field::SOURCE, Value::Object(source.0));
            editor.put(clip, Field::PLACEMENT, placement);
        }
        Ok(())
    });
    result.expect("an edit in memory that checks nothing cannot fail");
}

const SOURCES: u128 = 1 << 32;

fn track_id(index: usize) -> TrackId {
    TrackId::from_raw(1 + index as u128)
}

/// Eighth notes walking the chord of whichever bar each note falls in.
fn add_arpeggio(editor: &mut Editor, source: SourceId, clip_start: Ticks, length: Ticks) {
    let step = TICKS_PER_QUARTER / 2;
    for i in 0..length / step {
        let bar = (clip_start + i * step) / TICKS_PER_WHOLE;
        let chord = CHORDS[(bar % CHORDS.len() as i64) as usize];
        let birth = Birth::Note {
            source,
            start: i * step,
            length: step * 3 / 4,
            key: chord[(i % chord.len() as i64) as usize],
            velocity: if i % 4 == 0 { 110 } else { 80 },
        };
        let note = editor.new_id();
        editor.put(note, Field::BIRTH, birth);
    }
}

/// Small deterministic generator: the same seed gives the same project forever,
/// which `rand` does not promise across versions.
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    #[allow(clippy::should_implement_trait)] // an endless generator, not an iterator
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_TIME;

    #[test]
    fn is_deterministic_and_has_the_requested_size() {
        let p = project(200, 7);
        assert_eq!(p, project(200, 7));
        assert_ne!(p, project(200, 8));
        assert_eq!(p.clips().len(), 200);
        assert_eq!(p.tracks_in_order().len(), TRACK_COUNT);
        assert_eq!(p.tracks_in_order()[0].name, "Synth");
    }

    #[test]
    fn the_largest_project_is_valid() {
        let project = project(MAX_CLIPS, 7);
        assert_eq!(project.clips().len(), MAX_CLIPS);
        assert!(project.end() < MAX_TIME);
    }

    #[test]
    fn clips_show_their_whole_source() {
        let project = project(200, 7);
        for clip in project.clips() {
            let source = project.source(clip.source).unwrap();
            assert_eq!((clip.source_start, clip.source_end), (0, source.end));
            if clip.kind == TrackKind::Instrument {
                assert!(!project.notes(clip.source).is_empty());
            }
        }
    }
}
