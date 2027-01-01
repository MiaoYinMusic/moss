//! What is heard alone and on this computer only: a zone of a Sampler, or an audio file.
//! The engine has one place for both, so one ends the other.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use moss_audio_engine::{AudioProcessor, NoteEvent, Transport};
use moss_project_model::{FileHash, SlotId, Sound, ZoneId};

use super::{FileState, Sounds};
use crate::state::Core;
use crate::{SAMPLE_RATE, Session, SessionError};

const MISSING: &str = "The file is missing. Put it back into the project and try again.";

/// The position of a file that has been heard to its end.
const END: u64 = u64::MAX;

/// 2 ms, so that a start in the middle does not click.
const FADE: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listening {
    pub file: FileHash,
    /// The frame that is heard, counted at [`SAMPLE_RATE`]. `None` while the file is read.
    pub frame: Option<u64>,
}

#[derive(Default)]
pub(crate) enum Preview {
    #[default]
    None,
    Zone {
        id: ZoneId,
        slot: SlotId,
        held: bool,
        active: Arc<AtomicBool>,
        /// What its player plays, and since when.
        sound: Sound,
        since: Instant,
        /// A hand has pulled it meanwhile, so it stays what the window shows.
        follows: bool,
    },
    File {
        file: FileHash,
        from: u64,
        /// `None` while the file is read. So whatever ends this ends the wish, too, and
        /// nothing begins to play later.
        position: Option<Arc<AtomicU64>>,
    },
}

impl Preview {
    pub(super) fn file(&self) -> Option<FileHash> {
        match self {
            Self::File { file, .. } => Some(*file),
            _ => None,
        }
    }
}

impl Core {
    pub(crate) fn end_preview(&mut self) {
        self.changed.files.extend(self.preview.file());
        if !matches!(self.preview, Preview::None) {
            self.preview = Preview::None;
            self.engine.preview(None);
        }
    }

    /// Returns whether one was heard, or was going to be.
    pub(crate) fn stop_file(&mut self) -> bool {
        let is_file = self.preview.file().is_some();
        if is_file {
            self.end_preview();
        }
        is_file
    }

    pub(super) fn tick_preview(&mut self) {
        let is_over = match &self.preview {
            Preview::None => false,
            Preview::Zone { id, active, .. } => {
                !active.load(Ordering::Acquire) || self.editor.project().zone(*id).is_none()
            }
            Preview::File { position, .. } => {
                let is_at_end = |at: &Arc<AtomicU64>| at.load(Ordering::Relaxed) == END;
                self.transport.playing
                    || self.engine.has_failed()
                    || position.as_ref().is_some_and(is_at_end)
            }
        };
        if is_over {
            self.end_preview();
        }
    }
}

impl Session {
    /// Plays a file alone, from one of its frames, counted at [`SAMPLE_RATE`]. Nobody else
    /// hears it, and it is in no bounce.
    pub fn play_file(&mut self, file: FileHash, from: u64) -> Result<(), SessionError> {
        if self.transport().recording {
            return Err(SessionError::say(
                "Stop recording before you listen to a file.",
            ));
        }
        if self.transport().playing && self.follow_state().is_following {
            return Err(SessionError::say(
                "Wait for shared playback to end before you listen to a file.",
            ));
        }
        if let Some(problem) = self.output_problem() {
            return Err(SessionError::say(problem));
        }
        self.look_for_file(file)?;
        self.end_audition();
        if self.transport().playing {
            self.recording.hear(&self.core);
            self.core.stop_playing();
        }
        self.core.end_preview();
        self.core.preview = Preview::File {
            file,
            from,
            position: None,
        };
        self.sounds.start_file(&mut self.core);
        Ok(())
    }

    /// Fails if it is not on this computer, and asks for one that the others may have.
    fn look_for_file(&mut self, file: FileHash) -> Result<(), SessionError> {
        let problem = match self.file_state(file) {
            FileState::Ready | FileState::Loading(_) | FileState::OnDisk => return Ok(()),
            FileState::Damaged => "The file is damaged. Replace it with a good copy.",
            FileState::Unsupported(reason) => reason,
            FileState::Missing if !self.is_with_others(file) => MISSING,
            FileState::Missing | FileState::Downloading(_) => {
                self.fetch_file(Some(file));
                "The file has not arrived yet. Wait a moment and try again."
            }
        };
        Err(SessionError::say(problem))
    }

    pub fn stop_file(&mut self) {
        self.core.stop_file();
    }

    /// The file that is played alone, or is going to be.
    pub fn listening(&self) -> Option<Listening> {
        let Preview::File {
            file,
            from,
            position,
        } = &self.core.preview
        else {
            return None;
        };
        let frame = position.as_ref().map(|at| at.load(Ordering::Relaxed));
        (frame != Some(END)).then_some(Listening {
            file: *file,
            // What is heard first is still on its way to the speakers.
            frame: frame.map(|frame| frame.max(*from)),
        })
    }
}

impl Sounds {
    /// Begins to play the file once it has been read.
    pub(super) fn start_file(&self, core: &mut Core) {
        let Preview::File {
            file,
            from,
            position: position @ None,
        } = &mut core.preview
        else {
            return;
        };
        let file = *file;
        if let Some(sound) = self.files.sound(file) {
            *from = (*from).min(sound.samples.len() as u64 / 2);
            let latency = core.engine.output().latency.as_secs_f64() * SAMPLE_RATE;
            let player = Player::new(sound.samples.clone(), *from, latency.round() as usize);
            *position = Some(player.position.clone());
            core.engine.preview(Some(Box::new(player)));
            core.changed.files.insert(file);
            return;
        }
        match self.files.state(file) {
            FileState::Missing => core.notice(MISSING),
            // The cache has said so.
            FileState::Damaged | FileState::Unsupported(_) => (),
            _ => return,
        }
        core.end_preview();
    }
}

struct Player {
    samples: Arc<[f32]>,
    cursor: usize,
    /// How much later what it writes is heard.
    latency: usize,
    /// What is left of the fade at the start.
    fade: usize,
    position: Arc<AtomicU64>,
}

impl Player {
    fn new(samples: Arc<[f32]>, from: u64, latency: usize) -> Self {
        Self {
            samples,
            cursor: from as usize,
            latency,
            fade: if from == 0 { 0 } else { FADE },
            position: Arc::new(AtomicU64::new(from)),
        }
    }
}

impl AudioProcessor for Player {
    /// It is taken out and does not come back.
    fn silence(&mut self) {
        self.position.store(END, Ordering::Relaxed);
    }

    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let frames = self.samples.as_chunks::<2>().0;
        let rest = frames.get(self.cursor..).unwrap_or_default();
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            let gain = (FADE - self.fade) as f32 / FADE as f32;
            self.fade = self.fade.saturating_sub(1);
            [*l, *r] = rest.get(i).map_or([0.; 2], |frame| frame.map(|x| x * gain));
        }
        self.cursor += left.len();
        let heard = self.cursor.saturating_sub(self.latency);
        let is_over = heard >= frames.len();
        let position = if is_over { END } else { heard as u64 };
        self.position.store(position, Ordering::Relaxed);
    }
}
