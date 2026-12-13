use std::fmt;

use crate::{Bpm, Clip, ClipContent, ClipId, Note, Project, Ticks, Track, TrackId, TrackKind};

/// Nothing in a project may end later than this, some 39 hours at 120 bpm.
/// Views and the engine may size buffers by a clip's length.
const MAX_END: Ticks = 1 << 28;

/// Every possible edit to a [`Project`].
///
/// Commands carry ids and absolute values, never indices or deltas, so one can
/// be logged, replayed, sent to a peer or produced by an agent unchanged.
/// Replicas agree only if they apply the same commands in the same order;
/// merging concurrent edits is not solved here.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    SetTempo(Bpm),
    AddTrack(Track),
    /// The track must have no clips left.
    RemoveTrack(TrackId),
    AddClip(Clip),
    MoveClip {
        clip: ClipId,
        track: TrackId,
        start: Ticks,
    },
    RemoveClip(ClipId),
    /// Applied in order, all or nothing.
    Batch(Vec<Command>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    UnknownTrack(TrackId),
    UnknownClip(ClipId),
    DuplicateTrack(TrackId),
    DuplicateClip(ClipId),
    TrackNotEmpty(TrackId),
    /// Negative start, a length that is not positive, or an end that is too
    /// far away.
    InvalidRange {
        start: Ticks,
        length: Ticks,
    },
    /// A key, velocity or time outside the range that [`Note`] documents.
    InvalidNote(Note),
    /// Notes on an audio track, or audio on an instrument track.
    ContentMismatch(TrackId),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTrack(id) => write!(f, "no such track: {id:?}"),
            Self::UnknownClip(id) => write!(f, "no such clip: {id:?}"),
            Self::DuplicateTrack(id) => write!(f, "track already exists: {id:?}"),
            Self::DuplicateClip(id) => write!(f, "clip already exists: {id:?}"),
            Self::TrackNotEmpty(id) => write!(f, "track still has clips: {id:?}"),
            Self::InvalidRange { start, length } => {
                write!(f, "invalid clip range: start {start}, length {length}")
            }
            Self::InvalidNote(note) => write!(f, "invalid note: {note:?}"),
            Self::ContentMismatch(id) => {
                write!(f, "clip content does not match the kind of track {id:?}")
            }
        }
    }
}

impl std::error::Error for ModelError {}

impl Project {
    /// Applies `command` and returns the command that undoes it.
    ///
    /// On error the project is unchanged.
    pub fn apply(&mut self, command: Command) -> Result<Command, ModelError> {
        match command {
            Command::SetTempo(bpm) => Ok(Command::SetTempo(std::mem::replace(&mut self.bpm, bpm))),
            Command::AddTrack(track) => {
                let id = track.id;
                if self.tracks.contains_key(&id) {
                    return Err(ModelError::DuplicateTrack(id));
                }
                self.tracks.insert(id, track);
                Ok(Command::RemoveTrack(id))
            }
            Command::RemoveTrack(id) => {
                if self.clips.values().any(|c| c.track == id) {
                    return Err(ModelError::TrackNotEmpty(id));
                }
                let track = self.tracks.remove(&id);
                track
                    .map(Command::AddTrack)
                    .ok_or(ModelError::UnknownTrack(id))
            }
            Command::AddClip(clip) => {
                let id = clip.id;
                if self.clips.contains_key(&id) {
                    return Err(ModelError::DuplicateClip(id));
                }
                check_range(clip.start, clip.length)?;
                self.check_content(clip.track, &clip.content)?;
                if let ClipContent::Notes(notes) = &clip.content {
                    notes.iter().try_for_each(check_note)?;
                }
                self.clips.insert(id, clip);
                Ok(Command::RemoveClip(id))
            }
            Command::MoveClip { clip, track, start } => {
                let current = self.clip(clip).ok_or(ModelError::UnknownClip(clip))?;
                check_range(start, current.length)?;
                self.check_content(track, &current.content)?;
                let inverse = Command::MoveClip {
                    clip,
                    track: current.track,
                    start: current.start,
                };
                if let Some(current) = self.clips.get_mut(&clip) {
                    current.track = track;
                    current.start = start;
                }
                Ok(inverse)
            }
            Command::RemoveClip(id) => self
                .clips
                .remove(&id)
                .map(Command::AddClip)
                .ok_or(ModelError::UnknownClip(id)),
            Command::Batch(commands) => {
                let mut inverses = Vec::with_capacity(commands.len());
                for command in commands {
                    match self.apply(command) {
                        Ok(inverse) => inverses.push(inverse),
                        Err(error) => {
                            for inverse in inverses.into_iter().rev() {
                                self.apply(inverse)
                                    .expect("undoing a command that was just applied");
                            }
                            return Err(error);
                        }
                    }
                }
                inverses.reverse();
                Ok(Command::Batch(inverses))
            }
        }
    }

    fn check_content(&self, track: TrackId, content: &ClipContent) -> Result<(), ModelError> {
        let kind = self
            .track(track)
            .ok_or(ModelError::UnknownTrack(track))?
            .kind;
        match (kind, content) {
            (TrackKind::Instrument, ClipContent::Notes(_))
            | (TrackKind::Audio, ClipContent::Tone { .. }) => Ok(()),
            _ => Err(ModelError::ContentMismatch(track)),
        }
    }
}

fn check_range(start: Ticks, length: Ticks) -> Result<(), ModelError> {
    let end = start.checked_add(length);
    if start < 0 || length <= 0 || end.is_none_or(|end| end > MAX_END) {
        return Err(ModelError::InvalidRange { start, length });
    }
    Ok(())
}

/// Notes may reach past the end of their clip; they are cut there.
fn check_note(note: &Note) -> Result<(), ModelError> {
    let valid = note.key < 128
        && (1..128).contains(&note.velocity)
        && check_range(note.start, note.length).is_ok();
    valid.then_some(()).ok_or(ModelError::InvalidNote(*note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TICKS_PER_BAR;

    const A: TrackId = TrackId::from_raw(1);
    const B: TrackId = TrackId::from_raw(2);
    const KEYS: TrackId = TrackId::from_raw(3);
    const C1: ClipId = ClipId::from_raw(10);

    fn track(id: TrackId, kind: TrackKind) -> Command {
        Command::AddTrack(Track {
            id,
            name: format!("{id:?}"),
            kind,
            order: 0,
        })
    }

    fn tone(id: ClipId, track: TrackId) -> Command {
        Command::AddClip(Clip {
            id,
            track,
            start: 0,
            length: TICKS_PER_BAR,
            content: ClipContent::Tone { seed: 0 },
        })
    }

    const NOTE: Note = Note {
        start: 0,
        length: 240,
        key: 60,
        velocity: 100,
    };

    fn notes(note: Note) -> Command {
        Command::AddClip(Clip {
            id: ClipId::from_raw(12),
            track: KEYS,
            start: 0,
            length: TICKS_PER_BAR,
            content: ClipContent::Notes(vec![NOTE, note]),
        })
    }

    fn project() -> Project {
        let mut p = Project::default();
        p.apply(Command::Batch(vec![
            track(A, TrackKind::Audio),
            track(B, TrackKind::Audio),
            track(KEYS, TrackKind::Instrument),
            tone(C1, A),
        ]))
        .unwrap();
        p
    }

    #[test]
    fn every_command_is_undone_by_its_inverse() {
        let commands = [
            Command::SetTempo(Bpm::new(93.0).unwrap()),
            Command::AddTrack(Track {
                id: TrackId::from_raw(9),
                name: "new".into(),
                kind: TrackKind::Audio,
                order: 5,
            }),
            Command::RemoveTrack(B),
            tone(ClipId::from_raw(11), B),
            Command::MoveClip {
                clip: C1,
                track: B,
                start: 480,
            },
            Command::RemoveClip(C1),
            notes(NOTE),
            Command::Batch(vec![Command::RemoveClip(C1), Command::RemoveTrack(A)]),
        ];
        for command in commands {
            let before = project();
            let mut p = before.clone();
            let inverse = p.apply(command.clone()).unwrap();
            assert_ne!(p, before, "{command:?} changed nothing");
            p.apply(inverse).unwrap();
            assert_eq!(p, before, "{command:?} was not undone");
        }
    }

    #[test]
    fn move_keeps_identity_across_tracks() {
        let mut p = project();
        p.apply(Command::MoveClip {
            clip: C1,
            track: B,
            start: 960,
        })
        .unwrap();
        let clip = p.clip(C1).unwrap();
        assert_eq!((clip.track, clip.start), (B, 960));
        assert_eq!(p.clips().len(), 1);
    }

    #[test]
    fn rejected_commands_leave_the_project_unchanged() {
        let move_to = |track, start| Command::MoveClip {
            clip: C1,
            track,
            start,
        };
        let cases = [
            (move_to(A, -1), "negative start"),
            (move_to(A, Ticks::MAX), "end overflows"),
            (move_to(KEYS, 0), "audio on an instrument track"),
            (move_to(TrackId::from_raw(99), 0), "unknown track"),
            (tone(C1, A), "duplicate clip"),
            (notes(Note { key: 128, ..NOTE }), "key out of range"),
            (
                notes(Note {
                    velocity: 0,
                    ..NOTE
                }),
                "velocity out of range",
            ),
            (notes(Note { start: -1, ..NOTE }), "note before its clip"),
            (
                notes(Note {
                    length: Ticks::MAX,
                    ..NOTE
                }),
                "endless note",
            ),
            (Command::RemoveTrack(A), "track has clips"),
            (
                Command::Batch(vec![move_to(B, 960), move_to(A, -1)]),
                "second half of a batch fails",
            ),
        ];
        for (command, why) in cases {
            let mut p = project();
            assert!(p.apply(command).is_err(), "{why} was accepted");
            assert_eq!(p, project(), "{why} left a change behind");
        }
    }
}
