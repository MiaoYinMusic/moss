//! Whether the file of a frozen track still sounds like the track.

use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::playback::track_renders::PassageSound;
use crate::{Clip, FileHash, MAX_TIME, ParseHashError, Project, Slot, TrackId, TrackKind};

/// What a track plays in front of its fader, as two hashes. Where they stay the same, a new
/// file would sound the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreezeKey {
    /// What lies on the track: its regions as they are heard, its instrument and its inserts.
    pub(crate) own: [u8; 32],
    /// What it follows: the tempo in the first half, and the time signatures.
    pub(crate) around: [u8; 32],
}

/// This many bytes of [`FreezeKey::around`] are about the tempo.
const TEMPO: usize = 16;

impl FreezeKey {
    /// Whether a file with this key keeps to the tempo of the project.
    pub fn is_in_time(&self, project: &Project) -> bool {
        self.around[..TEMPO] == project.freeze_key_around()[..TEMPO]
    }
}

/// 128 hexadecimal digits, for the name of the file.
impl fmt::Display for FreezeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", FileHash(self.own), FileHash(self.around))
    }
}

impl FromStr for FreezeKey {
    type Err = ParseHashError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (own, around) = text.split_at_checked(64).ok_or(ParseHashError)?;
        let half = |text: &str| text.parse::<FileHash>().map(|hash| hash.0);
        Ok(Self {
            own: half(own)?,
            around: half(around)?,
        })
    }
}

/// Whether the instrument of its own track plays it, and not a version.
fn plays_live(clip: &Clip) -> bool {
    clip.sound_from == clip.track && clip.pinned.is_none()
}

impl Project {
    /// `None` if this track cannot be frozen: it has no regions, sends a part of its
    /// instrument elsewhere, listens to a side chain, or has a slot that needs a newer Moss.
    pub fn freeze_key(&self, track: TrackId) -> Option<FreezeKey> {
        Some(FreezeKey {
            own: self.freeze_key_of(track)?,
            around: self.freeze_key_around(),
        })
    }

    /// The part of the key that belongs to the track.
    pub(crate) fn freeze_key_of(&self, track: TrackId) -> Option<[u8; 32]> {
        if !self.track(track)?.kind.has_clips() || self.output_mask(track) != 0 {
            return None;
        }
        self.clips_on(track).next()?;
        let mut hash = Sha256::new();
        // Another number if Moss plays the same track in another way.
        hash.update(b"moss freeze 1\0");
        self.hash_files(track, &mut hash)?;
        self.hash_music(track, &mut hash)?;
        for slot in self.slots(track).iter().filter(|slot| !slot.bypassed) {
            self.hash_slot(slot, &mut hash)?;
        }
        Some(hash.finalize().into())
    }

    fn freeze_key_around(&self) -> [u8; 32] {
        let mut tempo = Sha256::new();
        tempo.update(self.tempo.first().get().to_le_bytes());
        self.tempo.hash_changes(&mut tempo);
        let mut bars = Sha256::new();
        for (start, signature) in self.bars().signatures() {
            bars.update(start.to_le_bytes());
            bars.update([signature.beats(), signature.unit()]);
        }
        let mut around = <[u8; 32]>::from(tempo.finalize());
        around[TEMPO..].copy_from_slice(&bars.finalize()[TEMPO..]);
        around
    }

    /// Recordings, and regions of notes that play a version.
    fn hash_files(&self, track: TrackId, hash: &mut Sha256) -> Option<()> {
        let passages = match self.track(track)?.kind {
            TrackKind::Audio => {
                let mut spans = self.audio_spans(track);
                // A cut that nobody hears.
                spans.iter_mut().for_each(|span| span.joined.clear());
                Self::audio_passages(track, spans)
            }
            _ => self.passages_of(track, |clip| !plays_live(clip)),
        };
        hash.update((passages.len() as u64).to_le_bytes());
        for passage in &passages {
            hash.update(passage.start.to_le_bytes());
            hash.update(postcard::to_stdvec(&self.hashed_pieces(passage)?).ok()?);
            match &passage.sound {
                // Another render of the same notes can be another performance.
                PassageSound::Notes { version, .. } => {
                    let version = self.version(*version)?;
                    hash.update(version.file.0);
                    hash.update(version.gain.to_le_bytes());
                }
                PassageSound::Audio(spans) => {
                    for span in spans {
                        // Fine enough for a tick at any tempo, and without the last bits.
                        let frame = (self.exact_frame(span)? * 256.).round() as i64;
                        hash.update(frame.to_le_bytes());
                    }
                }
                PassageSound::Live { .. } => {}
            }
        }
        Some(())
    }

    /// What the instrument of the track plays by itself.
    fn hash_music(&self, track: TrackId, hash: &mut Sha256) -> Option<()> {
        let clips = self.clips_on(track);
        let clips: Vec<_> = clips.filter(|c| !c.muted && plays_live(c)).collect();
        let mut music = self.performance_of(clips.iter().copied());
        self.process_midi(track, &mut music, clips);
        hash.update((music.notes.len() as u64).to_le_bytes());
        for note in music.notes {
            hash.update(note.start.to_le_bytes());
            hash.update(note.end.to_le_bytes());
            hash.update([note.key, note.velocity]);
        }
        hash.update((music.controls.len() as u64).to_le_bytes());
        for control in music.controls {
            let control = (control.tick, control.kind, control.amount);
            hash.update(postcard::to_stdvec(&control).ok()?);
        }
        Some(())
    }

    fn hash_slot(&self, slot: &Slot, hash: &mut Sha256) -> Option<()> {
        if slot.device.midi_effect().is_some() {
            // The notes have been through it.
            return Some(());
        }
        if slot.device.needs_update() || slot.side_chain.is_some() {
            return None;
        }
        // The file stays as it is when somebody installs another build.
        let slot = Slot {
            plugin_build: None,
            ..slot.clone()
        };
        hash.update(self.settings_hash(&slot, 0, MAX_TIME)?);
        Some(())
    }
}
