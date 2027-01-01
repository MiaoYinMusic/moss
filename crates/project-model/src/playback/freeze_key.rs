//! Whether the file of a frozen track still sounds like the track.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::playback::algorithms::Hashed;
use crate::playback::track_renders::{PassageSound, Stretch};
use crate::project::logarithms::Logarithms;
use crate::{
    Clip, Device, FileHash, MAX_TIME, ParseHashError, Project, Slot, Ticks, TrackId, TrackKind,
};

/// What a track plays in front of its fader, as two hashes. Where they stay the same, a new
/// file would sound the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreezeKey {
    /// What the track plays: its regions as they are heard, its instrument and its inserts.
    pub(crate) own: [u8; 32],
    /// What it follows: the tempo in the first half, and the time signatures and everything that
    /// its side chains hear in the second.
    pub(crate) around: [u8; 32],
}

/// The longest sound after the end of what is rendered.
pub const LONGEST_TAIL_SECONDS: f64 = 30.0;

/// This many bytes of [`FreezeKey::around`] are about the tempo.
const TEMPO: usize = 16;

impl FreezeKey {
    /// Whether a file with this key keeps to the tempo of the project.
    pub fn is_in_time(&self, project: &Project) -> bool {
        self.around[..TEMPO] == project.hash_tempo()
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
    /// instrument elsewhere, or plays or hears something that needs a newer Moss.
    pub fn freeze_key(&self, track: TrackId) -> Option<FreezeKey> {
        Some(FreezeKey {
            own: self.freeze_key_of(track)?,
            around: self.freeze_key_around(track)?,
        })
    }

    /// The part of the key that belongs to the track.
    pub(crate) fn freeze_key_of(&self, track: TrackId) -> Option<[u8; 32]> {
        if !self.track(track)?.kind.has_clips() || self.output_mask(track) != 0 {
            return None;
        }
        self.played_on(track).next()?;
        let mut hash = Sha256::new();
        // Another number if Moss plays the same track in another way.
        hash.update(b"moss freeze 1\0");
        self.hash_files(track, MAX_TIME, &mut hash)?;
        self.hash_music(track, MAX_TIME, &mut hash)?;
        for slot in self.slots(track).iter().filter(|slot| !slot.bypassed) {
            self.hash_slot(slot, MAX_TIME, &mut hash)?;
        }
        Some(hash.finalize().into())
    }

    fn freeze_key_around(&self, track: TrackId) -> Option<[u8; 32]> {
        let mut rest = Sha256::new();
        for (start, signature) in self.bars().signatures() {
            rest.update(start.to_le_bytes());
            rest.update([signature.beats(), signature.unit()]);
        }
        let strips = self.steering(track);
        let end = self.freeze_end(track).unwrap_or_default();
        for &id in &strips {
            self.hash_steering(id, &strips, end, &mut rest)?;
        }
        let mut around = [0; 32];
        around[..TEMPO].copy_from_slice(&self.hash_tempo());
        around[TEMPO..].copy_from_slice(&rest.finalize()[TEMPO..]);
        Some(around)
    }

    fn hash_tempo(&self) -> [u8; TEMPO] {
        let mut hash = Sha256::new();
        hash.update(self.tempo.first().get().to_le_bytes());
        self.tempo.hash_changes(&mut hash);
        let hash = <[u8; 32]>::from(hash.finalize());
        std::array::from_fn(|i| hash[i])
    }

    /// The strips that the side chains of a track hear, directly or through others.
    pub fn steering(&self, track: TrackId) -> BTreeSet<TrackId> {
        let slots = self.slots(track).iter().filter(|slot| !slot.bypassed);
        self.upstream(slots.filter_map(|slot| self.heard_side_chain(slot)))
    }

    /// Where the file of a track ends at the latest. Nothing that comes later is in it.
    pub fn freeze_end(&self, track: TrackId) -> Option<Ticks> {
        let clips = self.played_on(track).filter(|clip| !clip.muted);
        let end = clips.map(|clip| clip.repeats_until).max()?;
        let tail = self.tempo.ticks_for_seconds(end, LONGEST_TAIL_SECONDS);
        Some(end + tail.ceil() as Ticks)
    }

    /// Whether the inserts of a track can still do something else after this, although none of
    /// its regions plays any more.
    pub fn moves_after(&self, track: TrackId, tick: Ticks) -> bool {
        let mut slots = self.slots(track).iter().filter(|slot| !slot.bypassed);
        slots.any(|slot| {
            let mut curves = self
                .automated_knobs(slot.id)
                .filter_map(|of| self.heard_curve(of));
            self.heard_side_chain(slot).is_some()
                || curves.any(|curve| curve.points().last().is_some_and(|p| p.0 > tick))
        })
    }

    /// What one of the strips of [`Self::steering`] plays, and how the others hear it. A freeze
    /// plays the instruments, so the notes count and not the versions of them. What begins at
    /// `end` or later does not count.
    fn hash_steering(
        &self,
        id: TrackId,
        strips: &BTreeSet<TrackId>,
        end: Ticks,
        hash: &mut Sha256,
    ) -> Option<()> {
        self.hash_route(
            id,
            strips,
            Stretch::to_the_end(0, end, Hashed::Now),
            Logarithms::SAME_EVERYWHERE,
            hash,
        )?;
        if let Some((from, pair)) = self.track(id)?.input {
            hash.update(from.raw().to_le_bytes());
            hash.update([pair]);
        }
        hash.update(self.output_mask(id).to_le_bytes());
        self.hash_files(id, end, hash)?;
        self.hash_music(id, end, hash)?;
        for slot in self.slots(id).iter().filter(|slot| !slot.bypassed) {
            self.hash_slot(slot, end, hash)?;
        }
        Some(())
    }

    /// Recordings, and regions of notes that play a version.
    fn hash_files(&self, track: TrackId, end: Ticks, hash: &mut Sha256) -> Option<()> {
        let mut passages = match self.track(track)?.kind {
            TrackKind::Audio => {
                let mut spans = self.audio_spans(track);
                // A cut that nobody hears.
                spans.iter_mut().for_each(|span| span.joined.clear());
                Self::audio_passages(track, spans)
            }
            _ => self.passages_of(track, |clip| !plays_live(clip)),
        };
        passages.retain(|passage| passage.start < end);
        hash.update((passages.len() as u64).to_le_bytes());
        for passage in &passages {
            hash.update(passage.start.to_le_bytes());
            hash.update(postcard::to_stdvec(&self.hashed_pieces(passage, Hashed::Now)?).ok()?);
            if let Some(algorithm) = passage.slicing_algorithm() {
                hash.update(algorithm);
            }
            match &passage.sound {
                // Another render of the same notes can be another performance.
                PassageSound::Notes { version, .. } => {
                    let version = self.version(*version)?;
                    hash.update(version.file.0);
                    if self.output_mask(track) != 0 {
                        hash.update(postcard::to_stdvec(&version.outputs).ok()?);
                    }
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
    fn hash_music(&self, track: TrackId, end: Ticks, hash: &mut Sha256) -> Option<()> {
        let clips = self.played_on(track);
        let clips: Vec<_> = clips.filter(|c| !c.muted && plays_live(c)).collect();
        let mut music = self.performance_of(clips.iter().copied());
        self.process_midi(track, &mut music, clips);
        music.notes.retain(|note| note.start < end);
        music.controls.retain(|control| control.tick < end);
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

    fn hash_slot(&self, slot: &Slot, end: Ticks, hash: &mut Sha256) -> Option<()> {
        if slot.device.midi_effect().is_some() {
            // The notes have been through it.
            return Some(());
        }
        if slot.device.needs_update() {
            return None;
        }
        // The file stays as it is when somebody installs another build.
        let slot = Slot {
            plugin_build: None,
            ..slot.clone()
        };
        hash.update(self.settings_hash(&slot, Stretch::to_the_end(0, end, Hashed::Now))?);
        if let Device::Instrument { number: 3, .. } = slot.device {
            // The Wave Synth. Versions that do not know it froze silence under the key without
            // this. Another number if Moss plays the same settings in another way, also if only one
            // of the effects of the mixer does that it plays inside.
            hash.update(b"wave 1");
        }
        if let Some(source) = self.heard_side_chain(&slot) {
            hash.update(b"side chain");
            hash.update(source.raw().to_le_bytes());
        }
        Some(())
    }
}
