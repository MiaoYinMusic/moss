//! Deterministic synthetic projects for rendering and playback tests.

use crate::{
    Clip, ClipContent, ClipId, Command, Note, Project, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks,
    Track, TrackId, TrackKind,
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

/// Eight tracks sharing `clip_count` clips of random position and length.
/// Track one is the instrument track. The same arguments give the same project.
///
/// `clip_count` must not exceed [`MAX_CLIPS`].
pub fn project(clip_count: usize, seed: u64) -> Project {
    let mut rng = SplitMix64(seed);
    let mut project = Project::default();
    let mut apply = |command| {
        project
            .apply(command)
            .expect("synthetic commands are valid");
    };

    for (i, name) in NAMES.iter().enumerate() {
        apply(Command::AddTrack(Track {
            id: track_id(i),
            name: (*name).to_owned(),
            kind: match i {
                0 => TrackKind::Instrument,
                _ => TrackKind::Audio,
            },
            order: i as i64 * 1_000,
        }));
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
        let content = match t {
            0 => ClipContent::Notes(arpeggio(start, length)),
            _ => ClipContent::Tone { seed: rng.next() },
        };
        apply(Command::AddClip(Clip {
            id: ClipId::from_raw(0x1000 + n as u128),
            track: track_id(t),
            start,
            length,
            content,
        }));
    }
    project
}

fn track_id(index: usize) -> TrackId {
    TrackId::from_raw(1 + index as u128)
}

/// Eighth notes walking the chord of whichever bar each note falls in.
fn arpeggio(clip_start: Ticks, length: Ticks) -> Vec<Note> {
    let step = TICKS_PER_QUARTER / 2;
    (0..length / step)
        .map(|i| {
            let bar = (clip_start + i * step) / TICKS_PER_WHOLE;
            let chord = CHORDS[(bar % CHORDS.len() as i64) as usize];
            Note {
                start: i * step,
                length: step * 3 / 4,
                key: chord[(i % chord.len() as i64) as usize],
                velocity: if i % 4 == 0 { 110 } else { 80 },
            }
        })
        .collect()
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

    #[test]
    fn is_deterministic_and_has_the_requested_size() {
        let p = project(200, 7);
        assert_eq!(p, project(200, 7));
        assert_ne!(p, project(200, 8));
        assert_eq!(p.clips().len(), 200);
        assert_eq!(p.tracks_in_order().len(), TRACK_COUNT);
    }

    #[test]
    fn the_largest_project_is_valid() {
        assert_eq!(project(MAX_CLIPS, 7).clips().len(), MAX_CLIPS);
    }

    #[test]
    fn notes_stay_inside_their_clip() {
        for clip in project(200, 7).clips() {
            if let ClipContent::Notes(notes) = &clip.content {
                assert!(!notes.is_empty());
                assert!(
                    notes
                        .iter()
                        .all(|n| n.start >= 0 && n.start + n.length <= clip.length)
                );
            }
        }
    }
}
