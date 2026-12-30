//! What the effects of other people make of a track, as files.
//!
//! An instrument and the effects of its owner right behind it are rendered from
//! the notes, see `instrument_renders.rs`. Everything behind that, and every plug-in on an
//! audio track, works on sound that depends on the arrangement: where a region is
//! cut, how loud it is, what lies on top of it. So each stretch of a track that
//! sounds in one go, a [`Passage`], is printed as it is heard there.
//!
//! The strip is cut into [`Segment`]s, neighbouring plug-ins of one owner. The
//! computer of each owner prints what it makes of the print before.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::RangeInclusive;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::playback::algorithms::Algorithms;
use crate::playback::instrument_renders::hash_of;
use crate::project::logarithms::Logarithms;
use crate::project::value::{PrintBirth, PrintPiece};
use crate::{
    AudioSpan, Automated, Bend, Bpm, ChangeId, Clip, ClipId, Curve, Device, FileHash, Fit, Motion,
    PersonId, PrintId, Project, SAMPLE_RATE, Slot, SlotId, Ticks, TrackId, TrackKind, VersionId,
};

/// For so many frames a print goes on behind the end of its passage, because what is cut there
/// rings on for a moment. The curves of the effects go on, too.
pub const PRINT_RINGS_ON: f64 = 0.05 * SAMPLE_RATE;

/// Neighbouring effects with one owner, and Moss's own effects in front of them
/// and between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// `None`: everybody who has the plug-ins may print it.
    pub owner: Option<PersonId>,
    /// The sound has been through these, the last one belongs to the owner. They
    /// begin with the first effect that is not in the files of the instrument, so
    /// those of earlier segments are in it, too. Bypassed ones are not.
    pub through: Vec<SlotId>,
    /// How many of them belong to the segments before.
    pub before: usize,
}

/// A stretch of a track that its effects work on in one go: one region, or the
/// part of it that is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    pub track: TrackId,
    pub start: Ticks,
    pub end: Ticks,
    pub sound: PassageSound,
    /// The regions that are heard in it.
    pub clips: Vec<ClipId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PassageSound {
    /// Recordings. They touch each other: the takes of a comp, or one region.
    Audio(Vec<AudioSpan>),
    /// An instrument that plays on every computer.
    Live {
        source: crate::SourceId,
        zero: Ticks,
    },
    /// The file of an instrument.
    Notes {
        version: VersionId,
        fit: Fit,
        /// Where beat zero of its source lies.
        zero: Ticks,
        gain_db: f64,
        /// Whether the sound goes on behind the passage. See [`Project::rings`].
        rings: bool,
    },
}

/// A file with the sound of a passage behind some effects.
#[derive(Clone, Debug, PartialEq)]
pub struct Print {
    pub tempo: crate::TempoMap,
    pub id: PrintId,
    pub file: FileHash,
    /// Multiply the samples by this: files are turned down before they clip.
    pub gain: f64,
    pub bpm: Bpm,
    pub frames: u64,
    /// Of the passage. What the file has after that is the tail.
    pub length: Ticks,
    pub(crate) recipe: PrintRecipe,
    /// The effects, each with a hash of how it was set and how it moved.
    pub(crate) effects: Vec<EffectHash>,
    /// What went in, so that a region that was trimmed can use a part of it.
    pub(crate) pieces: Vec<PrintPiece>,
}

/// An effect with a hash of how it was set and how it moved.
type EffectHash = (SlotId, [u8; 32]);

/// Everything that decides how a print sounds, as a hash.
pub type PrintRecipe = [u8; 32];

/// A part of a print, on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Printed {
    pub print: PrintId,
    pub file: FileHash,
    pub start: Ticks,
    pub end: Ticks,
    /// In the file.
    pub first_frame: u64,
    /// What the samples must be multiplied by.
    pub gain: f64,
    /// Those that are not in the file.
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    /// How much of these fades lies before and behind it, as in an [`AudioSpan`].
    pub fade_in_before_ms: f64,
    pub fade_out_after_ms: f64,
    /// Where the sound of the file ends that goes on behind `end`. `None` if the
    /// passage ends in the middle of the file, and the sound with it.
    pub last_frame: Option<u64>,
}

/// A passage that has to be printed.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintJob {
    pub tempo: crate::TempoMap,
    pub passage: Passage,
    pub segment: Segment,
    /// The sound behind the segments before. `None`: there are none, so it is the
    /// passage itself.
    pub input: Option<PrintId>,
    pub recipe: PrintRecipe,
    pub(crate) effects: Vec<EffectHash>,
}

impl PrintJob {
    pub fn plays_instrument(&self) -> bool {
        self.input.is_none() && matches!(self.passage.sound, PassageSound::Live { .. })
    }
}

/// A finished one.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPrint {
    /// Of the moment when it began, not of when it ended.
    pub job: PrintJob,
    pub file: FileHash,
    pub gain: f64,
    pub bpm: Bpm,
    pub frames: u64,
}

/// Prints, found by what they were made from. Of several, the newest one.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Prints {
    all: BTreeMap<PrintId, (ChangeId, Print)>,
    by_recipe: BTreeMap<PrintRecipe, PrintId>,
    /// By the last effect. The newest last.
    by_effect: BTreeMap<SlotId, Vec<PrintId>>,
}

/// What is hashed. Adding something changes all recipes, and everything would be
/// printed again.
#[derive(Serialize)]
struct Ingredients {
    pieces: Vec<Piece>,
    length: Ticks,
    bpm: u64,
    /// Relative to the start. The first one is the bar in which it begins.
    signatures: Vec<(Ticks, u8, u8)>,
    effects: Vec<[u8; 32]>,
}

#[derive(Serialize)]
pub(super) struct Piece {
    file: FileHash,
    start: Ticks,
    end: Ticks,
    first_frame: i64,
    frames: u64,
    gain: u64,
    speed: u64,
    fades: [u64; 4],
    seams: [bool; 2],
    flex: Option<[u8; 32]>,
}

impl Project {
    /// The effects of a track behind its instrument that need somebody who has
    /// them, and who that is. Empty if everybody can do all of them.
    pub fn segments(&self, track: TrackId) -> Vec<Segment> {
        let has_clips = |track: &crate::Track| track.kind.has_clips();
        if !self.track(track).is_some_and(has_clips) {
            // Their sound does not belong to regions.
            return Vec::new();
        }
        let mut segments: Vec<Segment> = Vec::new();
        let mut through = Vec::new();
        for slot in self.later_effects(track) {
            through.push(slot.id);
            if slot.device.has_knobs() {
                continue;
            }
            match segments.last_mut() {
                Some(last) if last.owner == slot.owner => last.through.clone_from(&through),
                last => {
                    let before = last.map_or(0, |last| last.through.len());
                    segments.push(Segment {
                        owner: slot.owner,
                        through: through.clone(),
                        before,
                    });
                }
            }
        }
        segments
    }

    /// The effects behind those that are in the files of the instrument, without
    /// bypassed ones.
    fn later_effects(&self, track: TrackId) -> impl Iterator<Item = &Slot> {
        let slots = self.slots(track);
        let in_files = self.first_segment(track).last().map(|slot| slot.id);
        let first = slots.iter().position(|slot| Some(slot.id) == in_files);
        let is_instrument = |slot: &Slot| slot.device.is_instrument() && !slot.device.has_knobs();
        let first = first.map_or(0, |last| last + 1);
        (slots[first..].iter()).filter(move |slot| !slot.bypassed && !is_instrument(slot))
    }

    /// What its effects have to work on, in the order of time.
    ///
    /// On instrument tracks it reads all notes, so do not ask in every frame.
    pub fn passages(&self, track: TrackId) -> Vec<Passage> {
        self.passages_of(track, |_| true)
    }

    /// The same as if only some regions were there.
    pub fn passages_of(&self, track: TrackId, is_there: impl Fn(&Clip) -> bool) -> Vec<Passage> {
        match self.track(track).map(|track| track.kind) {
            Some(TrackKind::Audio) => {
                Self::audio_passages(track, self.audio_spans_of(track, is_there))
            }
            Some(TrackKind::Instrument) => self.note_passages(track, is_there),
            _ => Vec::new(),
        }
    }

    /// Group the spans heard by the planner, including any gaps in a selection.
    pub fn audio_passages(track: TrackId, spans: Vec<AudioSpan>) -> Vec<Passage> {
        let mut passages: Vec<Passage> = Vec::new();
        for span in spans {
            // The takes of a comp go through the effects together.
            if let Some(last) = passages.last_mut()
                && let PassageSound::Audio(spans) = &mut last.sound
                && (spans.last()).is_some_and(|it| {
                    it.end == span.start
                        && ((it.seam_after && span.seam_before)
                            || it.cross_out != crate::FadeType::Out)
                })
            {
                last.end = span.end;
                last.clips.push(span.clip);
                last.clips.dedup();
                spans.push(span);
                continue;
            }
            passages.push(Passage {
                track,
                start: span.start,
                end: span.end,
                clips: vec![span.clip],
                sound: PassageSound::Audio(vec![span]),
            });
        }
        passages
    }

    fn note_passages(&self, track: TrackId, is_there: impl Fn(&Clip) -> bool) -> Vec<Passage> {
        let clips = self.clips_on(track);
        let clips = clips
            .filter(|clip| !clip.muted && clip.kind == TrackKind::Instrument && is_there(clip));
        let mut versions = HashMap::new();
        let mut passages: Vec<Passage> = Vec::new();
        for clip in clips {
            for (start, end) in clip.passes() {
                if clip.pinned.is_none()
                    && clip.sound_from == track
                    && self
                        .instrument(track)
                        .is_some_and(|s| s.device.has_knobs() && !s.bypassed)
                {
                    passages.push(Passage {
                        track,
                        start,
                        end,
                        clips: vec![clip.id],
                        sound: PassageSound::Live {
                            source: clip.source,
                            zero: start - clip.source_start,
                        },
                    });
                    continue;
                }
                // Two placements of the same notes can inherit different controls.
                let key = (
                    clip.id,
                    (!self.has_one_clock(clip)).then_some(start),
                    self.cut(clip, start),
                );
                let found = versions
                    .entry(key)
                    .or_insert_with(|| self.version_at(clip, start).map(|(v, fit)| (v.id, fit)));
                let Some((version, fit)) = *found else {
                    continue;
                };
                passages.push(Passage {
                    track,
                    start,
                    end,
                    clips: vec![clip.id],
                    sound: PassageSound::Notes {
                        version,
                        fit,
                        zero: start - clip.source_start,
                        gain_db: clip.gain_db,
                        rings: self.version(version).is_some_and(|version| {
                            end - (start - clip.source_start) >= version.length
                        }) || self.rings(clip, start, fit),
                    },
                });
            }
        }
        // The halves of a split region play on, and nothing sounds twice after two
        // people have split the same one.
        passages.sort_by(|a, b| {
            a.notes_key()
                .cmp(&b.notes_key())
                .then(a.start.cmp(&b.start))
        });
        passages.dedup_by(|next, kept| {
            let joins = next.notes_key() == kept.notes_key() && next.start <= kept.end;
            if joins {
                kept.end = kept.end.max(next.end);
                kept.clips.append(&mut next.clips);
                if let PassageSound::Notes { rings, .. } = &mut kept.sound
                    && let PassageSound::Notes { rings: next, .. } = next.sound
                {
                    *rings |= next;
                }
            }
            joins
        });
        passages.sort_by_key(|passage| (passage.start, passage.end));
        passages
    }

    /// What was made of a passage by everything through `segment`. `None` if what
    /// goes in is not known.
    ///
    /// It is the same for copies in the same place of a bar, except of what
    /// [goes with the song](Self::goes_with_the_song).
    pub fn print_recipe(&self, passage: &Passage, segment: &Segment) -> Option<PrintRecipe> {
        let found = self.print_hashes(
            passage,
            segment,
            Logarithms::SAME_EVERYWHERE,
            Algorithms::Numbered,
        );
        found.map(|found| found.0)
    }

    fn print_hashes(
        &self,
        passage: &Passage,
        segment: &Segment,
        logarithms: Logarithms,
        algorithms: Algorithms,
    ) -> Option<(PrintRecipe, Vec<EffectHash>)> {
        let start = passage.start;
        let (end, until) = self.hashed_ends(passage, segment, algorithms);
        let effects = segment.through.iter().map(|id| {
            let slot = self.slot(*id)?;
            let hash = self.effect_hash(slot, start, end, until, logarithms, algorithms)?;
            Some((*id, hash))
        });
        let effects: Vec<_> = effects.collect::<Option<_>>()?;
        let bar = self.bars().at(start);
        let signature =
            |(at, it): (Ticks, crate::TimeSignature)| (at - start, it.beats(), it.unit());
        let later = self.bars().signatures();
        let later = later.filter(|(at, _)| (start + 1..end).contains(at));
        let first = std::iter::once((bar.start, bar.signature));
        let ingredients = Ingredients {
            pieces: self.hashed_pieces(passage, algorithms)?,
            length: passage.end - start,
            bpm: self.tempo.bpm_at(start as f64).get().to_bits(),
            signatures: first.chain(later).map(signature).collect(),
            effects: effects.iter().map(|(_, hash)| *hash).collect(),
        };
        let mut hash = Sha256::new();
        // Another number if prints become better, and everything is printed again.
        hash.update(b"moss print 1\0");
        hash.update(postcard::to_stdvec(&ingredients).ok()?);
        self.tempo.from(start, end).hash_changes(&mut hash);
        Some((hash.finalize().into(), effects))
    }

    /// The most that [`PRINT_RINGS_ON`] can be behind this end. A print without a side chain keeps
    /// the tempo of its end.
    fn moment_after(&self, start: Ticks, end: Ticks) -> Ticks {
        let of_the_song = self.tempo.after_frames(end, PRINT_RINGS_ON);
        let own = (self.tempo.from(start, end)).after_frames(end - start, PRINT_RINGS_ON);
        of_the_song.max(own).ceil() as Ticks
    }

    /// Whether an instrument plays that sounds different in each place of the song. In a Wave
    /// Synth the LFOs and the phases of the waves are where the song says, and in a Sampler
    /// its LFOs and what is left to chance, if they move something.
    ///
    /// The envelopes of a Sampler for pitch and filter do not count, although they go on every
    /// 32 frames of the song: a copy between two of these steps differs by less than one.
    pub fn goes_with_the_song(&self, passage: &Passage) -> bool {
        const MOVED_BY_THE_SONG: RangeInclusive<u16> = 7000..=7024;
        let is_live = matches!(passage.sound, PassageSound::Live { .. });
        let slot = self.instrument(passage.track).filter(|_| is_live);
        slot.is_some_and(|slot| match slot.device {
            Device::Instrument { number: 2, .. } => {
                let mut knobs = slot.knobs.range(MOVED_BY_THE_SONG);
                knobs.any(|(_, amount)| *amount != 0.)
                    || self.sounds(slot.id).any(|sound| sound.turn_of.is_some())
                    || self.automated_knobs(slot.id).any(|of| {
                        matches!(of, Automated::Knob(_, id) if MOVED_BY_THE_SONG.contains(&id))
                            && self.heard_curve(of).is_some()
                    })
            }
            Device::Instrument { number, .. } => number == 3,
            _ => false,
        })
    }

    /// The same window and carried controllers feed the hash and the print.
    pub fn live_performance(&self, passage: &Passage) -> Option<crate::Performance> {
        let PassageSound::Live { zero, .. } = passage.sound else {
            return None;
        };
        self.performance_of_passage(passage, zero)
    }

    /// The notes of the file that goes in, for effects that hear them. The recipe has
    /// them in that of the file. `None` if these effects do not hear them either while
    /// their owner plays the song, who then has a file of the instrument or of other
    /// effects, or if another version was chosen.
    pub fn notes_of_file(&self, job: &PrintJob) -> Option<crate::Performance> {
        let passage = &job.passage;
        let PassageSound::Notes {
            zero,
            fit: Fit::Exact | Fit::Uncut,
            ..
        } = passage.sound
        else {
            return None;
        };
        let owner = self.instrument(passage.track)?.owner;
        let clip = self.clip(*passage.clips.first()?)?;
        let is_live =
            job.input.is_none() && clip.sound_from == passage.track && owner == job.segment.owner;
        is_live.then(|| self.performance_of_passage(passage, zero))?
    }

    fn performance_of_passage(&self, passage: &Passage, zero: Ticks) -> Option<crate::Performance> {
        let mut clip = self.clip(*passage.clips.first()?)?.clone();
        clip.start = passage.start;
        clip.source_start = passage.start - zero;
        clip.source_end = passage.end - zero;
        clip.length = passage.end - passage.start;
        clip.repeats_until = passage.end;
        clip.looped = crate::Loop::Off;
        let mut music = self.performance_alone(&[&clip]);
        if let Some(notes) = self.midi_part(&clip, passage.start) {
            music.notes = notes;
            if self.midi_chain(passage.track).is_some_and(|c| c.has_arp()) {
                music
                    .controls
                    .retain(|c| c.kind != crate::ControlKind::Controller(64));
            }
        }
        Some(music)
    }

    pub(super) fn hashed_pieces(
        &self,
        passage: &Passage,
        algorithms: Algorithms,
    ) -> Option<Vec<Piece>> {
        Some(match &passage.sound {
            PassageSound::Live { .. } => {
                let music = self.live_performance(passage)?;
                let mut hash = Sha256::new();
                hash.update(b"moss live notes 1");
                for n in music.notes {
                    hash.update((n.start - passage.start).to_le_bytes());
                    hash.update((n.end - passage.start).to_le_bytes());
                    hash.update([n.key, n.velocity]);
                }
                hash.update(b"controllers");
                for c in music.controls {
                    hash.update(
                        postcard::to_stdvec(&(c.tick - passage.start, c.kind, c.amount)).ok()?,
                    );
                }
                // Nothing did so up to 0.2.13.
                if algorithms == Algorithms::Numbered && self.goes_with_the_song(passage) {
                    let start = passage.start;
                    let frame = self.tempo.frames_at(start as f64);
                    let place = (start, frame, self.bars().at(start).index);
                    hash.update(b"place");
                    hash.update(postcard::to_stdvec(&place).ok()?);
                }
                vec![Piece {
                    file: FileHash(hash.finalize().into()),
                    start: 0,
                    end: passage.end - passage.start,
                    first_frame: 0,
                    frames: 0,
                    gain: 0,
                    speed: 1f64.to_bits(),
                    fades: [0; 4],
                    seams: [false; 2],
                    flex: None,
                }]
            }
            PassageSound::Audio(spans) => (spans.iter())
                .map(|span| Piece {
                    file: span.file,
                    start: span.start - passage.start,
                    end: span.end - passage.start,
                    first_frame: span.first_frame as i64,
                    frames: span.frames,
                    gain: span.gain_db.to_bits(),
                    speed: span.speed.to_bits(),
                    fades: [
                        span.fade_in_ms,
                        span.fade_out_ms,
                        span.fade_in_before_ms,
                        span.fade_out_after_ms,
                    ]
                    .map(f64::to_bits),
                    seams: [span.seam_before, span.seam_after],
                    flex: self.recipe_flex(span),
                })
                .collect(),
            PassageSound::Notes {
                version,
                zero,
                gain_db,
                rings,
                ..
            } => {
                let version = self.version(*version)?;
                vec![Piece {
                    // Two renders of one recipe are equally good.
                    file: FileHash(version.recipe.full),
                    start: 0,
                    end: passage.end - passage.start,
                    first_frame: passage.start - zero,
                    frames: 0,
                    gain: gain_db.to_bits(),
                    speed: (self.tempo.bpm_at(passage.start as f64).get()
                        / version.tempo.bpm_at((passage.start - zero) as f64).get())
                    .to_bits(),
                    fades: [0; 4],
                    // Whether it rings on at its end.
                    seams: [false, !rings],
                    flex: None,
                }]
            }
        })
    }

    // A trim uses the same stretch as the whole file, but its recipe
    // depends only on the clocks inside it and the user's Flex markers.
    fn recipe_flex(&self, span: &AudioSpan) -> Option<[u8; 32]> {
        let Some((mode, map)) = span.flex.as_ref() else {
            return flex_hash(span);
        };
        if !map.changes_tempo() {
            return flex_hash(span);
        }
        let clip = self.clip(span.clip)?;
        let recording = self.recording(span.source)?;
        let tick = |frame: u64| recording.tick_of(frame as f64).round() as Ticks;
        let start = tick(span.first_frame);
        let end = tick(span.first_frame + span.frames);
        let mut hash = Sha256::new();
        hash.update(b"retimed audio");
        hash_region(&mut hash, span);
        hash.update(mode.number().to_le_bytes());
        hash.update([u8::from(clip.follow_tempo)]);
        let mut clock = |tempo: &crate::TempoMap| {
            let part = tempo.from(start, end);
            hash.update(part.first().get().to_le_bytes());
            hash.update((part.changes().count() as u64).to_le_bytes());
            part.hash_changes(&mut hash);
        };
        clock(&recording.tempo);
        // A take can follow the folder instead of the song. The song
        // clock is already part of the passage recipe.
        if !clip.follow_tempo {
            clock(&clip.time.source);
        }
        if self.track(clip.track)?.flex.is_some() {
            for point in self.flex(span.source).points() {
                hash.update(point.frame.to_le_bytes());
                hash.update(point.heard_at.to_le_bytes());
            }
        }
        Some(hash.finalize().into())
    }

    /// The insert chain still to be run after the source files. A bus
    /// has no files, so its entire chain runs in the print process.
    pub fn detector_effects(&self, id: TrackId) -> Vec<&Slot> {
        let segments = self.segments(id);
        self.later_effects(id)
            .skip(segments.last().map_or(0, |s| s.through.len()))
            .collect()
    }

    /// The strips that steer the effects of a segment, with all that plays into them.
    pub fn detector_tracks(&self, segment: &Segment) -> BTreeSet<TrackId> {
        let slots = &segment.through[segment.before..];
        self.upstream(
            slots
                .iter()
                .filter_map(|s| self.heard_side_chain(self.slot(*s)?)),
        )
    }

    /// The very files used by the recipe. Never substitute an older print
    /// or render while making a permanent file for somebody else.
    ///
    /// An instrument of Moss plays its own notes. Those that sound at `start`
    /// already are struck there, as at the left edge of a region.
    pub fn detector_passages(
        &self,
        id: TrackId,
        start: Ticks,
        end: Ticks,
    ) -> Option<Vec<(Passage, Option<Printed>)>> {
        self.detector_passages_with(id, start, end, Algorithms::Numbered)
    }

    fn detector_passages_with(
        &self,
        id: TrackId,
        start: Ticks,
        end: Ticks,
        algorithms: Algorithms,
    ) -> Option<Vec<(Passage, Option<Printed>)>> {
        if let Some((source, pair)) = self.track(id)?.input {
            // The bus starts with the instrument file, before the main strip's inserts.
            let mut inputs = Vec::new();
            for (mut p, _) in self.detector_passages_with(source, start, end, algorithms)? {
                if let PassageSound::Notes { version, .. } = p.sound
                    && self.version(version)?.outputs.contains_key(&pair)
                {
                    p.track = id;
                    inputs.push((p, None));
                }
            }
            return Some(inputs);
        }
        let segments = self.segments(id);
        for clip in self.clips_on(id).filter(|c| {
            !c.muted && c.kind == TrackKind::Instrument && c.start < end && c.repeats_until > start
        }) {
            // Every computer plays the instruments of Moss, and nobody makes a file of
            // a track without an instrument.
            if clip.pinned.is_none() && self.first_segment(clip.sound_from).is_empty() {
                continue;
            }
            for (a, _) in clip.passes().filter(|(a, b)| *a < end && *b > start) {
                if !self.version_at(clip, a)?.1.is_right() {
                    return None;
                }
            }
        }
        let mut found = Vec::new();
        for mut p in self.passages(id).into_iter().filter(|p| p.start < end) {
            let print = segments
                .last()
                .and_then(|s| self.print_with_algorithms(&p, s, algorithms));
            let mut last = p.end;
            if let Some(print) = print {
                last = last.max(
                    p.start + self.tempo.after_frames(p.start, print.frames as f64).ceil() as Ticks,
                );
            } else if let PassageSound::Notes {
                version,
                zero,
                rings,
                ..
            } = p.sound
            {
                let v = self.version(version)?;
                if rings {
                    last = last.max(
                        zero + self
                            .tempo
                            .after_frames(zero, v.frames as f64 - v.beat_zero as f64)
                            .ceil() as Ticks,
                    );
                }
            }
            if last <= start {
                continue;
            }
            if !segments.is_empty() && print.is_none() {
                return None;
            }
            let placed = print.map(|print| self.placed(&p, print));
            if placed.is_none() && matches!(p.sound, PassageSound::Live { .. }) {
                p.start = p.start.max(start);
            }
            found.push((p, placed));
        }
        Some(found)
    }

    /// All curves count up to `until`. What plays counts up to `end`, because nothing that begins
    /// later is in the print.
    fn detector_hash(
        &self,
        source: TrackId,
        start: Ticks,
        end: Ticks,
        until: Ticks,
        logarithms: Logarithms,
        algorithms: Algorithms,
    ) -> Option<[u8; 32]> {
        let mut hash = Sha256::new();
        hash.update(b"side chain 1");
        hash.update(source.raw().to_le_bytes());
        let tracks = self.inputs([source], |slot| self.hashed_side_chain(slot, algorithms));
        for &id in &tracks {
            let t = self.track(id)?;
            self.hash_route(id, &tracks, start, until, logarithms, &mut hash)?;
            for (p, print) in self.detector_passages_with(id, start, end, algorithms)? {
                hash.update((p.start - start).to_le_bytes());
                if let Some(print) = print {
                    hash.update(print.file.0);
                    hash.update(print.gain.to_le_bytes());
                } else {
                    hash.update(postcard::to_stdvec(&self.hashed_pieces(&p, algorithms)?).ok()?);
                    if let PassageSound::Notes { version, .. } = p.sound {
                        let v = self.version(version)?;
                        let file = match t.input {
                            Some((_, pair)) => *v.outputs.get(&pair)?,
                            None => v.file,
                        };
                        hash.update(file.0);
                        hash.update(v.gain.to_le_bytes());
                    }
                }
            }
            for slot in self.detector_effects(id) {
                hash.update(self.settings_hash(slot, start, until, algorithms)?);
                let source = self.hashed_side_chain(slot, algorithms);
                hash.update(source.map_or(0, TrackId::raw).to_le_bytes());
            }
        }
        Some(hash.finalize().into())
    }

    /// How a strip gets into those of `tracks` that it plays into. Its mute counts for all that
    /// hear it, and its fader only where its sound goes through that.
    pub(super) fn hash_route(
        &self,
        id: TrackId,
        tracks: &BTreeSet<TrackId>,
        start: Ticks,
        end: Ticks,
        logarithms: Logarithms,
        hash: &mut Sha256,
    ) -> Option<()> {
        let t = self.track(id)?;
        hash.update(id.raw().to_le_bytes());
        let mut level = |of| {
            if let Some(curve) = self.heard_curve(of) {
                let course = course(curve, start, end, logarithms);
                let values: Vec<_> = course.iter().map(|p| (p.0, p.1)).collect();
                let mut level = Sha256::new();
                level.update(postcard::to_stdvec(&values).unwrap_or_default());
                hash_bends(&mut level, &course);
                hash.update(level.finalize());
            } else {
                hash.update(self.fixed_value(of).unwrap_or_default().to_le_bytes());
            }
        };
        level(Automated::Mute(id));
        for folder in self.remote_faders(id) {
            level(Automated::Mute(folder));
        }
        let to = t.output.filter(|to| tracks.contains(to));
        let sends: Vec<_> = self
            .sends(id)
            .iter()
            .filter(|s| !s.bypassed && tracks.contains(&s.to))
            .collect();
        if to.is_some() || sends.iter().any(|s| s.tap != crate::Tap::PreFader) {
            level(Automated::Volume(id));
            for folder in self.remote_faders(id) {
                if to.is_some() && !self.volume_downstream(to, folder)
                    || sends.iter().any(|s| {
                        s.tap != crate::Tap::PreFader && !self.volume_downstream(Some(s.to), folder)
                    })
                {
                    level(Automated::Volume(folder));
                }
            }
        }
        if to.is_some() || sends.iter().any(|s| s.tap == crate::Tap::PostPan) {
            level(Automated::Pan(id));
        }
        for send in &sends {
            level(Automated::Level(send.id));
        }
        hash.update(to.map_or(0, TrackId::raw).to_le_bytes());
        for send in sends {
            hash.update(send.to.raw().to_le_bytes());
            hash.update(send.tap.number().to_le_bytes());
        }
        Some(())
    }

    /// `until` is `end`, or how far a print rings on behind it, see [`Self::detector_hash`].
    fn effect_hash(
        &self,
        slot: &Slot,
        start: Ticks,
        end: Ticks,
        until: Ticks,
        logarithms: Logarithms,
        algorithms: Algorithms,
    ) -> Option<[u8; 32]> {
        let settings = self.settings_hash(slot, start, until, algorithms)?;
        let Some(source) = self.hashed_side_chain(slot, algorithms) else {
            return Some(settings);
        };
        let mut hash = Sha256::new();
        hash.update(settings);
        hash.update(self.detector_hash(source, start, end, until, logarithms, algorithms)?);
        Some(hash.finalize().into())
    }

    pub(super) fn settings_hash(
        &self,
        slot: &Slot,
        start: Ticks,
        end: Ticks,
        algorithms: Algorithms,
    ) -> Option<[u8; 32]> {
        let mut hash = Sha256::new();
        match &slot.device {
            // Its notes are hashed. This one does not go through the sound.
            Device::Unknown | Device::MidiFx(_) => return None,
            Device::Plugin(plugin) => {
                match plugin.format {
                    crate::PluginFormat::AudioUnit => hash.update(b"au  "),
                    crate::PluginFormat::Vst3 => hash.update(b"vst3"),
                    _ => hash.update(postcard::to_stdvec(&plugin.text_identity()?).ok()?),
                }
                hash.update(plugin.class_id);
                if let Some(build) = slot.plugin_build {
                    hash.update(b"build");
                    hash.update(build);
                }
                hash.update(slot.state.map_or([0; 32], |state| state.0));
            }
            Device::Instrument { number, .. } => {
                hash.update(b"moss instrument");
                hash.update(number.to_le_bytes());
                hash.update(hash_of(&slot.knobs).0);
                for sound in self.sounds(slot.id) {
                    if let Some(of) = sound.turn_of {
                        hash.update(b"turn");
                        // Where that zone is among all, because a copy has other ids.
                        let place = self.sounds(slot.id).position(|it| it.id == of)?;
                        hash.update((place as u64).to_le_bytes());
                    }
                    hash.update(postcard::to_stdvec(&sound.zone).ok()?);
                    if sound.bounce {
                        hash.update(b"bounce");
                    }
                    if let Some(on) = sound.release {
                        hash.update(b"release");
                        hash.update([u8::from(on)]);
                    }
                }
            }
            Device::BuiltIn(effect) => {
                hash.update(b"moss");
                hash.update(effect.effect.to_le_bytes());
                hash.update(hash_of(&slot.knobs).0);
            }
        }
        let number = self.algorithm(slot);
        if let Some(number) = number.filter(|_| algorithms == Algorithms::Numbered) {
            hash.update(b"sound");
            hash.update([number]);
        }
        for of in self.automated_knobs(slot.id) {
            let Some(curve) = self.heard_curve(of) else {
                continue;
            };
            let number = match of {
                Automated::Knob(_, knob) => u32::from(knob),
                Automated::Parameter(_, id) => id,
                _ => continue,
            };
            hash.update(number.to_le_bytes());
            hash.update([motion_number(curve.motion())]);
            let course = course(curve, start, end, Logarithms::SAME_EVERYWHERE);
            for (tick, value, _) in &course {
                hash.update(tick.to_le_bytes());
                hash.update(value.to_bits().to_le_bytes());
            }
            hash_bends(&mut hash, &course);
            hash.update(Ticks::MAX.to_le_bytes());
        }
        Some(hash.finalize().into())
    }

    pub fn print(&self, id: PrintId) -> Option<&Print> {
        self.prints.all.get(&id).map(|(_, print)| print)
    }

    /// Where a recipe ends, and how far its curves go: what goes with the song rings on for a
    /// moment behind its end. Up to 0.2.13, a print knew nothing of the song there.
    fn hashed_ends(
        &self,
        passage: &Passage,
        segment: &Segment,
        algorithms: Algorithms,
    ) -> (Ticks, Ticks) {
        if algorithms == Algorithms::LeftOut {
            return (passage.end, passage.end);
        }
        let end = self.print_end(passage, segment);
        match self.goes_with_the_song(passage) {
            true => (end, end + self.moment_after(passage.start, end)),
            false => (end, end),
        }
    }

    /// The print of a passage behind `segment`, as everything is now.
    pub fn exact_print(&self, passage: &Passage, segment: &Segment) -> Option<&Print> {
        self.print_with_algorithms(passage, segment, Algorithms::Numbered)
    }

    fn print_with_algorithms(
        &self,
        passage: &Passage,
        segment: &Segment,
        algorithms: Algorithms,
    ) -> Option<&Print> {
        let mut accepted = self.accepted_logarithms(segment).iter();
        accepted.find_map(|logarithms| {
            let (recipe, _) = self.print_hashes(passage, segment, *logarithms, algorithms)?;
            self.print(*self.prints.by_recipe.get(&recipe)?)
        })
    }

    /// How the levels that a side chain hears may have been calculated in a print that still
    /// fits: the faders and sends of the tracks that go to its bus. Up to 0.2.12, Moss took
    /// the logarithms of the system. So what a Mac has printed stays right on a Mac. Another
    /// system cannot repeat them. The few that differ stay outdated there, as they were
    /// before, until something else makes the Mac print them again.
    fn accepted_logarithms(&self, segment: &Segment) -> &'static [Logarithms] {
        const ALL: [Logarithms; 2] = [Logarithms::SAME_EVERYWHERE, Logarithms::OF_THE_SYSTEM];
        let mut slots = segment.through.iter().filter_map(|id| self.slot(*id));
        let has_side_chain = slots.any(|slot| slot.side_chain.is_some());
        match cfg!(target_os = "macos") && has_side_chain {
            true => &ALL,
            false => &ALL[..1],
        }
    }

    /// The whole of it, where the passage lies.
    pub fn placed(&self, passage: &Passage, print: &Print) -> Printed {
        Printed {
            print: print.id,
            file: print.file,
            start: passage.start,
            end: passage.end,
            first_frame: 0,
            gain: print.gain,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            fade_in_before_ms: 0.0,
            fade_out_after_ms: 0.0,
            last_frame: Some(print.frames),
        }
    }

    /// Parts of an older print that may stand in: the same recordings through the
    /// same effects, but trimmed in another way or with other settings. Effects for
    /// which `must_fit` must have the settings of now, because this computer could
    /// play them right. The algorithm may be an older one: until the owner of the last
    /// effect has a new Moss, too, there is no other print, and without one nobody else
    /// would hear that effect.
    pub fn older_print(
        &self,
        passage: &Passage,
        segment: &Segment,
        must_fit: impl Fn(SlotId) -> bool,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<Vec<Printed>> {
        let found = self.older_print_of(passage, segment, &must_fit, &is_here);
        found.or_else(|| {
            // A part has just got a file of its own, and the effects have only heard
            // the whole source yet.
            let PassageSound::Notes { zero, gain_db, .. } = passage.sound else {
                return None;
            };
            let clip = self.clip(*passage.clips.first()?)?;
            let whole = self.whole_version(clip, passage.start);
            let (whole, fit) = whole.filter(|(_, fit)| *fit == Fit::Exact)?;
            let sound = PassageSound::Notes {
                version: whole.id,
                fit,
                zero,
                gain_db,
                rings: false,
            };
            let passage = Passage {
                sound,
                ..passage.clone()
            };
            self.older_print_of(&passage, segment, &must_fit, &is_here)
        })
    }

    fn older_print_of(
        &self,
        passage: &Passage,
        segment: &Segment,
        must_fit: impl Fn(SlotId) -> bool,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<Vec<Printed>> {
        // A stale print would hide somebody's new notes. Play them live. Only one from an older
        // Moss has the notes and the settings of now.
        if matches!(passage.sound, PassageSound::Live { .. }) {
            let print = self.print_with_algorithms(passage, segment, Algorithms::LeftOut)?;
            return is_here(print.file).then(|| vec![self.placed(passage, print)]);
        }
        let candidates = self.prints.by_effect.get(segment.through.last()?)?;
        let pieces = self.pieces(passage)?;
        // A partial print could contain another input across a junction,
        // or read a reversed recording from the wrong end.
        let whole = matches!(&passage.sound, PassageSound::Audio(spans) if spans.iter().any(|s|
            s.reversed || s.cross_in != crate::FadeType::Out || s.cross_out != crate::FadeType::Out));
        let accepted = self.accepted_logarithms(segment);
        let start = passage.start;
        let mut now = HashMap::new();
        let algorithms = [Algorithms::Numbered, Algorithms::LeftOut]
            .map(|algorithms| (algorithms, self.hashed_ends(passage, segment, algorithms)));
        for id in segment.through.iter().filter(|id| must_fit(**id)) {
            let slot = self.slot(*id)?;
            // Behind the end, a curve can move a slot that has no number, too.
            let has_two = algorithms[0].1 != algorithms[1].1
                || slot.side_chain.is_some()
                || self.algorithm(slot).is_some();
            let mut hashes = Vec::new();
            for &(algorithms, (end, until)) in &algorithms[..1 + usize::from(has_two)] {
                for with in accepted {
                    // A detector may have a print for only one of these recipes.
                    hashes.extend(self.effect_hash(slot, start, end, until, *with, algorithms));
                }
            }
            now.insert(*id, hashes);
        }
        let candidates = candidates.iter().rev().filter_map(|id| self.print(*id));
        // Far back, there is nothing that anybody remembers.
        candidates.take(500).find_map(|print| {
            let effects = print.effects.iter();
            let fits = effects.clone().map(|(id, _)| id).eq(&segment.through)
                && effects
                    .clone()
                    .all(|(id, hash)| now.get(id).is_none_or(|now| now.contains(hash)));
            (fits && is_here(print.file)).then_some(())?;
            if whole {
                let db = pieces.first()?.gain_db - print.pieces.first()?.gain_db;
                if print.length != passage.end - passage.start
                    || print.pieces.len() != pieces.len()
                    || !pieces.iter().zip(&print.pieces).all(|(new, old)| {
                        (new.gain_db - old.gain_db - db).abs() < 1e-9
                            && *old
                                == PrintPiece {
                                    gain_db: old.gain_db,
                                    ..*new
                                }
                    })
                {
                    return None;
                }
                let mut placed = self.placed(passage, print);
                placed.gain *= 10f64.powf(db / 20.);
                return Some(vec![placed]);
            }
            let mut parts: Vec<Printed> = Vec::new();
            for (index, piece) in pieces.iter().enumerate() {
                let part = print.part(self, passage, index, piece)?;
                match parts.last_mut() {
                    Some(last) if last.goes_on_in(&part, print, self.tempo()) => {
                        last.end = part.end;
                        last.fade_out_ms = part.fade_out_ms;
                        last.fade_out_after_ms = part.fade_out_after_ms;
                        last.last_frame = part.last_frame;
                    }
                    _ => parts.push(part),
                }
            }
            Some(parts)
        })
    }

    /// What goes into a passage, as it is kept with the print.
    fn pieces(&self, passage: &Passage) -> Option<Vec<PrintPiece>> {
        Some(match &passage.sound {
            PassageSound::Live { .. } => Vec::new(),
            PassageSound::Audio(spans) => (spans.iter())
                .map(|span| PrintPiece {
                    file: span.file,
                    start: span.start - passage.start,
                    end: span.end - passage.start,
                    first_frame: span.first_frame as i64,
                    frames: span.frames,
                    gain_db: span.gain_db,
                    speed: span.speed,
                    fade_in_ms: span.fade_in_ms,
                    fade_out_ms: span.fade_out_ms,
                    flex: flex_hash(span),
                })
                .collect(),
            PassageSound::Notes {
                version,
                zero,
                gain_db,
                ..
            } => {
                let version = self.version(*version)?;
                let frame =
                    |tick: Ticks| version.tempo.frames_at((tick - zero) as f64).round() as i64;
                let (first, last) = (frame(passage.start), frame(passage.end));
                vec![PrintPiece {
                    file: version.file,
                    start: 0,
                    end: passage.end - passage.start,
                    first_frame: version.beat_zero + first,
                    frames: last.saturating_sub(first).unsigned_abs(),
                    gain_db: *gain_db,
                    speed: self.tempo.bpm_at(passage.start as f64).get()
                        / version.tempo.bpm_at((passage.start - zero) as f64).get(),
                    fade_in_ms: 0.0,
                    fade_out_ms: 0.0,
                    flex: None,
                }]
            }
        })
    }

    /// What the computer of `me` should print now, in the order of time. Publish
    /// the result with [`Editor::publish_print`](crate::Editor::publish_print).
    ///
    /// These are my own effects, and those of people who are offline if `can_run`
    /// says that all of them work here. What is printed already comes again if it
    /// `is_wanted_again`.
    pub fn print_jobs(
        &self,
        me: PersonId,
        can_run: impl Fn(&Device) -> bool,
        is_online: impl Fn(PersonId) -> bool,
        is_wanted_again: impl Fn(TrackId, &PrintRecipe) -> bool,
    ) -> Vec<PrintJob> {
        let can_run = |device: &Device| !device.needs_update() && can_run(device);
        let is_mine = |segment: &Segment| {
            (segment.owner).is_none_or(|owner| owner == me || !is_online(owner))
                && (segment.through[segment.before..].iter())
                    .all(|id| self.slot(*id).is_some_and(|slot| can_run(&slot.device)))
                && (self.detector_tracks(segment).into_iter()).all(|id| {
                    self.detector_effects(id)
                        .iter()
                        .all(|slot| can_run(&slot.device))
                })
        };
        let mut jobs: Vec<PrintJob> = Vec::new();
        let mut planned = HashSet::new();
        for track in self.tracks.keys() {
            let segments = self.segments(*track);
            if !segments.iter().any(is_mine) {
                continue;
            }
            for passage in self.passages(*track) {
                if !self.is_settled(&passage, &is_online) {
                    continue;
                }
                let mut input = None;
                for segment in &segments {
                    let hashes = self.print_hashes(
                        &passage,
                        segment,
                        Logarithms::SAME_EVERYWHERE,
                        Algorithms::Numbered,
                    );
                    let Some((recipe, effects)) = hashes else {
                        break;
                    };
                    let is_again = is_mine(segment) && is_wanted_again(*track, &recipe);
                    if let Some(print) = self.exact_print(&passage, segment)
                        && !is_again
                    {
                        input = Some(print.id);
                        continue;
                    }
                    // Whoever comes later in the strip waits for this one.
                    if is_mine(segment) && planned.insert(recipe) {
                        jobs.push(PrintJob {
                            tempo: self.tempo.from(passage.start, passage.end),
                            passage: passage.clone(),
                            segment: segment.clone(),
                            input,
                            recipe,
                            effects,
                        });
                    }
                    break;
                }
            }
        }
        jobs.sort_by_key(|job| job.passage.start);
        jobs
    }

    /// Whether nobody is about to replace the file that goes in.
    fn is_settled(&self, passage: &Passage, is_online: impl Fn(PersonId) -> bool) -> bool {
        let PassageSound::Notes { fit, .. } = passage.sound else {
            return true;
        };
        let mut clips = passage.clips.iter().filter_map(|clip| self.clip(*clip));
        fit.is_right()
            || clips.all(|clip| {
                let instrument = self.first_segment(clip.sound_from);
                let owner = instrument.first().and_then(|slot| slot.owner);
                owner.is_some_and(|owner| !is_online(owner))
            })
    }
}

impl Passage {
    fn notes_key(&self) -> Option<(bool, u128, Ticks, u64)> {
        match self.sound {
            PassageSound::Notes {
                version,
                zero,
                gain_db,
                ..
            } => Some((false, version.raw(), zero, gain_db.to_bits())),
            PassageSound::Live { source, zero } => Some((true, source.raw(), zero, 0)),
            PassageSound::Audio(_) => None,
        }
    }
}

impl Print {
    // A stretched version may have a different speed at the trim than
    // at the start of the print. Compare only the part that will play.
    fn note_offset(&self, project: &Project, passage: &Passage, own: &PrintPiece) -> Option<f64> {
        let PassageSound::Notes { version, zero, .. } = passage.sound else {
            return None;
        };
        let version = project.version(version)?;
        let old = version
            .tempo
            .tick_at(own.first_frame as f64 - version.beat_zero as f64);
        let start = own.start + (passage.start - zero - old.round() as Ticks).max(0);
        let song = project.tempo();
        let length = passage.end - passage.start;
        let mut at = 0;
        loop {
            let difference = self.tempo.frames_between(start, start + at)
                - song.frames_between(passage.start, passage.start + at);
            // The file offset in the print was rounded to a frame.
            if difference.abs() > 2. {
                return None;
            }
            if at == length {
                return Some(self.tempo.frames_between(own.start, start));
            }
            let next = |tempo: &crate::TempoMap, from: Ticks| {
                tempo
                    .next_change((from + at) as f64)
                    .map_or(length, |t| (t - from).min(length))
            };
            at = next(&self.tempo, start).min(next(song, passage.start));
        }
    }

    /// Where the sound of `piece` is in this file, if it has all of it.
    fn part(
        &self,
        project: &Project,
        passage: &Passage,
        index: usize,
        piece: &PrintPiece,
    ) -> Option<Printed> {
        let span = match &passage.sound {
            PassageSound::Audio(spans) => Some(&spans[index]),
            PassageSound::Notes { .. } | PassageSound::Live { .. } => None,
        };
        let map = span.and_then(|span| span.flex.as_ref().map(|(_, map)| map));
        let output = |f: i64| map.map_or(f as f64, |map| map.output_frame(f as f64));
        let elapsed = |a, b| (output(b) - output(a)) / piece.speed;
        let ms = |a, b| elapsed(a, b) / SAMPLE_RATE * 1000.0;
        let check_notes = matches!(passage.sound, PassageSound::Notes { .. })
            && (self.tempo.constant().is_none() || project.tempo().constant().is_none());
        let (first, last) = (piece.first_frame, piece.first_frame + piece.frames as i64);
        let mut own = self.pieces.iter().enumerate();
        let (index, own) = own.find(|(_, own)| {
            let (own_first, own_last) = (own.first_frame, own.first_frame + own.frames as i64);
            // What has been rounded may miss a frame.
            let covers = own_first <= first + 1 && own_last >= last - 1;
            // What is faded out already cannot come back.
            let has_start = own.fade_in_ms == 0.0
                || ms(own_first, first) >= own.fade_in_ms
                || (first.abs_diff(own_first) <= 1 && piece.fade_in_ms == own.fade_in_ms);
            let has_end = own.fade_out_ms == 0.0
                || ms(last, own_last) >= own.fade_out_ms
                || (last.abs_diff(own_last) <= 1 && piece.fade_out_ms == own.fade_out_ms);
            (own.file, own.flex) == (piece.file, piece.flex)
                && (check_notes || (own.speed / piece.speed - 1.0).abs() < 1e-9)
                && covers
                && has_start
                && has_end
        })?;
        let (own_first, own_last) = (own.first_frame, own.first_frame + own.frames as i64);
        let starts = first.abs_diff(own_first) <= 1;
        let ends = last.abs_diff(own_last) <= 1;
        let begin = self.tempo.frames_at(own.start as f64);
        let offset = if check_notes {
            self.note_offset(project, passage, own)?
        } else {
            elapsed(own_first, first).max(0.)
        };
        let is_last = index + 1 == self.pieces.len();
        Some(Printed {
            print: self.id,
            file: self.file,
            start: passage.start + piece.start,
            end: passage.start + piece.end,
            first_frame: (begin + offset).round().max(0.0) as u64,
            gain: self.gain * 10f64.powf((piece.gain_db - own.gain_db) / 20.0),
            fade_in_ms: if starts && own.fade_in_ms == piece.fade_in_ms {
                0.0
            } else {
                piece.fade_in_ms
            },
            fade_out_ms: if ends && own.fade_out_ms == piece.fade_out_ms {
                0.0
            } else {
                piece.fade_out_ms
            },
            fade_in_before_ms: span.map_or(0.0, |span| span.fade_in_before_ms),
            fade_out_after_ms: span.map_or(0.0, |span| span.fade_out_after_ms),
            last_frame: (ends && is_last).then_some(self.frames),
        })
    }
}

impl Printed {
    /// Whether `next` is the same sound going on, so that no seam may be heard.
    fn goes_on_in(&self, next: &Self, print: &Print, tempo: &crate::TempoMap) -> bool {
        let end = self.first_frame as f64 + tempo.frames_between(self.start, self.end);
        self.print == print.id
            && self.end == next.start
            && (end - next.first_frame as f64).abs() <= 2.0
            && self.gain == next.gain
            && (self.fade_out_ms, next.fade_in_ms) == (0.0, 0.0)
    }
}

impl NewPrint {
    pub(crate) fn birth(&self, project: &Project) -> Option<PrintBirth> {
        let passage = &self.job.passage;
        Some(PrintBirth {
            effects: self.job.effects.clone(),
            recipe: self.job.recipe,
            file: self.file,
            gain: self.gain,
            bpm: self.bpm.get(),
            frames: self.frames,
            length: passage.end - passage.start,
            pieces: project.pieces(passage)?,
        })
    }
}

impl Prints {
    pub fn has_used(&self, slot: SlotId) -> bool {
        let mut prints = self.all.values();
        prints.any(|(_, print)| print.effects.iter().any(|(effect, _)| *effect == slot))
    }

    #[cfg(test)]
    pub fn ids(&self) -> impl Iterator<Item = PrintId> + '_ {
        self.all.keys().copied()
    }

    pub fn insert(
        &mut self,
        id: PrintId,
        created: ChangeId,
        birth: &PrintBirth,
        tempo: crate::TempoMap,
    ) {
        let print = Print {
            tempo,
            id,
            file: birth.file,
            gain: match birth.gain {
                gain if gain.is_finite() => gain.clamp(0.0, 1_000.0),
                _ => 1.0,
            },
            bpm: Bpm::new(birth.bpm).unwrap_or_default(),
            frames: birth.frames,
            length: birth.length,
            recipe: birth.recipe,
            effects: birth.effects.clone(),
            pieces: birth.pieces.clone(),
        };
        let recipe = print.recipe;
        let last = print.effects.last().map(|(slot, _)| *slot);
        if self.all.insert(id, (created, print)).is_some() {
            return;
        }
        let age = |id: &PrintId| (self.all.get(id).map(|(created, _)| *created), *id);
        if let Some(last) = last {
            let prints = self.by_effect.entry(last).or_default();
            prints.insert(prints.partition_point(|old| age(old) < age(&id)), id);
        }
        let newest = match self.by_recipe.get(&recipe) {
            Some(old) if age(old) > age(&id) => *old,
            _ => id,
        };
        self.by_recipe.insert(recipe, newest);
    }
}

/// A curve between two times, counted from the first. One that stays level is one
/// value, wherever its points are.
fn course(
    curve: &Curve,
    start: Ticks,
    end: Ticks,
    logarithms: Logarithms,
) -> Vec<(Ticks, f64, Bend)> {
    let (from, to) = (start as f64, end as f64);
    if curve.is_level(from, to) {
        return vec![(0, curve.at_with(from, logarithms), Bend::STRAIGHT)];
    }
    let part = curve.cut_with(start, end, logarithms);
    let (before, at_end) = part.split_at(part.partition_point(|p| p.0 < end));
    let mut points = before.to_vec();
    // Nothing is added where there is no jump, so that older prints still fit.
    if let [first, .., last] = at_end
        && curve.motion() != Motion::Step
        && first.1 != last.1
    {
        points.push(*first);
    }
    // Older prints have the end with the rounding of a fader.
    points.push((end, curve.at_with(to, logarithms), Bend::STRAIGHT));
    points.iter_mut().for_each(|p| p.0 -= start);
    points
}

/// Nothing is appended for straight lines, so that older prints still fit.
fn hash_bends(hash: &mut Sha256, course: &[(Ticks, f64, Bend)]) {
    for (i, (.., bend)) in course.iter().enumerate() {
        if !bend.is_straight() {
            hash.update(b"bend");
            hash.update((i as u64).to_le_bytes());
            hash.update(bend.get().to_le_bytes());
        }
    }
}

fn motion_number(motion: Motion) -> u8 {
    match motion {
        Motion::Fader => 0,
        Motion::Straight => 1,
        Motion::Step => 2,
    }
}

// Nothing is appended for old projects. Store the controls, never computed gains.
fn hash_region(hash: &mut Sha256, span: &AudioSpan) -> bool {
    let pitch = &span.pitch;
    if pitch.active() {
        hash.update(b"pitch");
        hash.update([pitch.version, pitch.transpose as u8, pitch.fine_tune as u8]);
        hash.update((pitch.notes.len() as u64).to_le_bytes());
        for n in pitch.notes.iter() {
            hash.update(n.from.to_le_bytes());
            hash.update(n.to.to_le_bytes());
            hash.update(n.heard.to_le_bytes());
            for v in n.values() {
                hash.update(v.to_le_bytes());
            }
        }
    }
    let settings = [
        u8::from(span.reversed) + 2 * u8::from(span.dormant_reverse),
        span.fade_type as u8,
        span.fade_in_curve as u8,
        span.fade_out_curve as u8,
        span.cross_in as u8,
        span.cross_out as u8,
    ];
    if settings == [0; 6] && span.stretch == 1. && span.joined.is_empty() {
        return pitch.active();
    }
    hash.update(b"region settings 1");
    hash.update(settings);
    hash.update(span.stretch.to_le_bytes());
    for cut in &span.joined {
        hash.update((cut.at - span.start).to_le_bytes());
        hash.update([cut.kind as u8, cut.curves[0] as u8, cut.curves[1] as u8]);
        hash.update(cut.ms.to_le_bytes());
    }
    for (ms, handle) in [span.fade_in_ms, span.fade_out_ms]
        .iter()
        .zip(span.handles_ms)
    {
        if handle < ms / 2. {
            hash.update(b"handle");
            hash.update(handle.to_le_bytes());
        }
    }
    true
}

fn flex_hash(span: &AudioSpan) -> Option<[u8; 32]> {
    let mut hash = Sha256::new();
    let changed = hash_region(&mut hash, span);
    let Some((mode, map)) = span.flex.as_ref() else {
        return changed.then(|| hash.finalize().into());
    };
    hash.update(mode.number().to_le_bytes());
    for point in map.points() {
        hash.update(point.frame.to_le_bytes());
        hash.update(point.heard_at.to_le_bytes());
    }
    Some(hash.finalize().into())
}

#[cfg(test)]
mod tempo_tests {
    use super::*;
    use crate::{
        Clock, Editor, NewRecording, NewVersion, Person, Plugin, RenderFingerprint,
        TICKS_PER_QUARTER as Q,
    };

    fn song(kind: TrackKind) -> (Editor, TrackId, Segment) {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut e = Editor::with_session(person, 1, Clock::fixed(1));
        let track = e.add_track(kind, "", None).unwrap();
        let effect = Plugin {
            format: crate::PluginFormat::Vst3,
            id: String::new(),
            class_id: [1; 16],
            name: "Echo".into(),
            vendor: "Test".into(),
            version: "1".into(),
            is_instrument: false,
        };
        e.add_slot(track, Device::Plugin(effect), None, None)
            .unwrap();
        let segment = e.project().segments(track).remove(0);
        (e, track, segment)
    }

    fn job(e: &Editor) -> PrintJob {
        let mut jobs = e
            .project()
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false);
        jobs.remove(0)
    }

    fn print(e: &mut Editor) {
        publish(e, job(e));
    }

    fn publish(e: &mut Editor, job: PrintJob) {
        e.publish_print(&NewPrint {
            bpm: job.tempo.bpm_at(0.),
            frames: job
                .tempo
                .frames_at((job.passage.end - job.passage.start) as f64) as u64,
            job,
            file: FileHash([9; 32]),
            gain: 1.,
        })
        .unwrap();
    }

    fn audio(matching: bool) -> (Editor, TrackId, ClipId, Segment) {
        let (mut e, track, segment) = song(TrackKind::Audio);
        e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
        e.add_points(Automated::Tempo, &[(8 * Q, 120.)]).unwrap();
        let recording = NewRecording {
            file: FileHash([2; 32]),
            frames: 400 * 24_000,
            beat_zero: 0,
            bpm: Some(Bpm::default()),
            follow_tempo: true,
        };
        let tempo = if matching {
            e.project().tempo().clone()
        } else {
            crate::TempoMap::default()
        };
        let clip = e
            .add_recording_with_tempo(track, recording, 0, 0, "", &tempo)
            .unwrap();
        e.trim_right(&[(clip, 16 * Q)]).unwrap();
        e.set_clip_fades(&[clip], 3000., 0.).unwrap();
        print(&mut e);
        (e, track, clip, segment)
    }

    #[test]
    fn an_old_print_can_hear_another_old_print() {
        let (mut e, voice, _) = song(TrackKind::Audio);
        let key = e.add_track(TrackKind::Audio, "Key", None).unwrap();
        let built_in = |effect, name: &str| {
            Device::BuiltIn(crate::BuiltIn {
                effect,
                name: name.into(),
            })
        };
        let echo = e.project().slots(voice)[0].device.clone();
        let reverb = e.add_slot(key, built_in(3, "Reverb"), None, None).unwrap();
        let freeze = Automated::Knob(reverb, 20);
        e.add_points(freeze, &[(0, 0.), (100, 1.)]).unwrap();
        e.add_slot(key, echo, None, None).unwrap();
        let compressor = e
            .add_slot(voice, built_in(2, "Compressor"), Some(0), None)
            .unwrap();
        e.set_side_chain(&[compressor], Some(key)).unwrap();
        for (track, file) in [(key, 2), (voice, 3)] {
            let recording = NewRecording {
                file: FileHash([file; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "").unwrap();
        }
        let legacy_hashes = |p: &Project, passage: &Passage, segment: &Segment| {
            p.print_hashes(
                passage,
                segment,
                Logarithms::SAME_EVERYWHERE,
                Algorithms::LeftOut,
            )
            .unwrap()
        };
        for (track, file) in [(key, 4), (voice, 5)] {
            let mut p = e.project().clone();
            if track == voice {
                // Let the fixture name the old detector file even with numbered lookup.
                let passage = &p.passages(key)[0];
                let segment = &p.segments(key)[0];
                let (old, _) = legacy_hashes(&p, passage, segment);
                let id = p.prints.by_recipe[&old];
                let numbered = p.print_recipe(passage, segment).unwrap();
                p.prints.by_recipe.insert(numbered, id);
            }
            let passage = p.passages(track).remove(0);
            let segment = p.segments(track).remove(0);
            let (recipe, effects) = legacy_hashes(&p, &passage, &segment);
            let tempo = p.tempo().from(passage.start, passage.end);
            let bpm = tempo.first();
            let job = PrintJob {
                tempo,
                passage,
                segment,
                input: None,
                recipe,
                effects,
            };
            e.publish_print(&NewPrint {
                job,
                file: FileHash([file; 32]),
                gain: 1.,
                bpm,
                frames: 96_000,
            })
            .unwrap();
        }
        // The recipe of 0.2.13 knows nothing of the song behind the end.
        let end = e.project().passages(voice)[0].end;
        e.add_points(freeze, &[(end + Q, 1.), (end + 2 * Q, 0.)])
            .unwrap();
        let p = e.project();
        let passage = &p.passages(voice)[0];
        let segment = &p.segments(voice)[0];
        assert!(
            p.detector_passages(key, passage.start, passage.end)
                .is_none()
        );
        assert!(p.exact_print(passage, segment).is_none());
        // The listener can run only the Compressor and has received both files.
        let parts = p
            .older_print(passage, segment, |id| id == compressor, |_| true)
            .unwrap();
        assert_eq!(parts[0].file, FileHash([5; 32]));
    }

    #[test]
    fn trimmed_audio_reads_the_print_on_the_output_clock() {
        let (mut e, track, clip, segment) = audio(false);
        e.trim_left(&[(clip, 4 * Q)]).unwrap();
        let p = e.project();
        let passage = &p.passages(track)[0];
        let older = p
            .older_print(passage, &segment, |_| false, |_| true)
            .unwrap();
        assert_eq!(
            (older[0].first_frame, older[0].last_frame),
            (192_000, Some(576_000))
        );
    }

    #[test]
    fn a_later_change_outside_the_trim_keeps_the_exact_print() {
        let (mut e, track, _, segment) = audio(false);
        let exact = |p: &Project| p.exact_print(&p.passages(track)[0], &segment).is_some();
        e.add_points(Automated::Tempo, &[(236 * Q, 90.)]).unwrap();
        assert!(exact(e.project()));
        e.add_points(Automated::Tempo, &[(12 * Q, 90.)]).unwrap();
        assert!(!exact(e.project()));
    }

    #[test]
    fn a_later_change_does_not_stretch_a_matching_recording() {
        let (mut e, track, _, segment) = audio(true);
        e.add_points(Automated::Tempo, &[(236 * Q, 90.)]).unwrap();
        let p = e.project();
        assert!(p.audio_spans(track)[0].flex.is_none());
        assert!(p.exact_print(&p.passages(track)[0], &segment).is_some());
    }

    #[test]
    fn a_note_print_must_follow_changes_inside_the_passage() {
        let (mut e, track, segment) = song(TrackKind::Instrument);
        let clip = e.add_midi_clip(track, 0, 16 * Q, "").unwrap();
        let version = e
            .publish_version(NewVersion {
                is_cut: false,
                source: e.project().clip(clip).unwrap().source,
                slots: vec![],
                recipe: RenderFingerprint {
                    full: [2; 32],
                    without_tempo: [3; 32],
                },
                file: FileHash([4; 32]),
                gain: 1.,
                bpm: Bpm::default(),
                beat_zero: 0,
                frames: 384_000,
                length: 16 * Q,
            })
            .unwrap();
        e.pin_version(clip, Some(version)).unwrap();
        print(&mut e);
        let mut passage = e.project().passages(track).remove(0);
        e.add_points(Automated::Tempo, &[(8 * Q, 60.)]).unwrap();
        let older = |p: &Passage| e.project().older_print(p, &segment, |_| false, |_| true);
        assert!(older(&passage).is_none());
        passage.end = 8 * Q;
        assert!(older(&passage).is_some());

        // A print made from a stretched version still fits when trimmed.
        passage.end = 16 * Q;
        print(&mut e);
        passage.start = 10 * Q;
        let trimmed = e
            .project()
            .older_print(&passage, &segment, |_| false, |_| true)
            .unwrap();
        assert_eq!(
            (trimmed[0].file, trimmed[0].first_frame),
            (FileHash([9; 32]), 288_000)
        );
    }

    #[test]
    fn only_a_jump_at_the_end_adds_to_a_course() {
        for (motion, points, len) in [
            // A fader reads 0 dB between two points a rounding error away from it.
            (Motion::Fader, vec![(0, -12.), (100, 0.), (200, -12.)], 2),
            (Motion::Straight, vec![(0, 0.2), (200, 0.4)], 2),
            (Motion::Step, vec![(0, 0.), (100, 1.), (100, 0.)], 2),
            (Motion::Straight, vec![(0, 0.2), (100, 0.8), (100, 0.1)], 3),
        ] {
            let curve = Curve::new(motion, points).unwrap();
            let course = course(&curve, 0, 100, Logarithms::SAME_EVERYWHERE);
            assert_eq!(course.len(), len, "{course:?}");
        }
    }

    #[test]
    fn print_bytes_stay_compatible() {
        let expected = [
            "274ae805d38877661c2ac83b3c805d72a65ed4d2aea6a48447c5995ec14d9ec6",
            "c45d1dee2ff3a4462734dfcf6577e2953707a0089f5458d694ebf2a278b51168",
        ];

        let (mut e, track, _, segment) = audio(false);
        let id = segment.through[0];
        let p = e
            .project()
            .slot(id)
            .unwrap()
            .device
            .plugin()
            .unwrap()
            .clone();
        for (d, expected) in [
            Device::Plugin(p.clone()),
            Device::Plugin(crate::Plugin {
                format: crate::PluginFormat::AudioUnit,
                ..p
            }),
        ]
        .into_iter()
        .zip(expected)
        {
            let old = e.project().slots(track)[0].id;
            e.replace_slot(old, d, None).unwrap();
            let project = e.project();
            let hash = project
                .print_recipe(&project.passages(track)[0], &project.segments(track)[0])
                .unwrap();
            assert_eq!(FileHash(hash).to_string(), expected);
        }
    }

    /// Somebody else has printed the Echo with 0.2.13, where the Limiter sounded different. Until
    /// they have a new Moss, there is nothing else from which everybody hears the Echo.
    #[test]
    fn a_print_with_the_old_sound_of_an_effect_stands_in_behind_a_live_instrument() {
        let (mut e, track, _) = song(TrackKind::Instrument);
        let synth = Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        let limiter = Device::BuiltIn(crate::BuiltIn {
            effect: 5,
            name: "Limiter".into(),
        });
        e.add_slot(track, synth, Some(0), None).unwrap();
        let limiter = e.add_slot(track, limiter, Some(0), None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * Q, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let note = |key| crate::NewNote {
            start: 0,
            length: Q,
            key,
            velocity: 100,
            hold: Default::default(),
        };
        e.add_notes(source, &[note(60)]).unwrap();
        let segment = e.project().segments(track).remove(0);
        let mut old = job(&e);
        assert!(matches!(old.passage.sound, PassageSound::Live { .. }));
        let same = Logarithms::SAME_EVERYWHERE;
        let hashes = (e.project()).print_hashes(&old.passage, &segment, same, Algorithms::LeftOut);
        let now = old.recipe;
        (old.recipe, old.effects) = hashes.unwrap();
        assert_ne!(old.recipe, now);
        publish(&mut e, old);

        let older = |e: &Editor, is_here: bool| {
            let p = e.project();
            let passage = &p.passages(track)[0];
            assert!(p.exact_print(passage, &segment).is_none());
            p.older_print(passage, &segment, |_| true, |_| is_here)
        };
        let found = older(&e, true).unwrap();
        assert_eq!((found[0].file, found[0].end), (FileHash([9; 32]), 4 * Q));
        assert!(older(&e, false).is_none());
        // It has the knobs and the notes of then, and would hide new ones.
        e.turn_knobs(limiter, &[(0, Some(3.))]).unwrap();
        assert!(older(&e, true).is_none());
        e.turn_knobs(limiter, &[(0, None)]).unwrap();
        assert!(older(&e, true).is_some());
        e.add_notes(source, &[note(64)]).unwrap();
        assert!(older(&e, true).is_none());
    }

    /// Up to 0.2.13, the recipe had each side chain, also one that the EQ does not listen to.
    #[test]
    fn an_old_print_behind_an_eq_with_an_unused_side_chain_stands_in() {
        let (mut e, bass, _) = song(TrackKind::Audio);
        let kick = e.add_track(TrackKind::Audio, "Kick", None).unwrap();
        for (track, file) in [(kick, 2), (bass, 3)] {
            let recording = NewRecording {
                file: FileHash([file; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "").unwrap();
        }
        let eq = Device::BuiltIn(crate::BuiltIn {
            effect: 1,
            name: "EQ".into(),
        });
        let eq = e.add_slot(bass, eq, Some(0), None).unwrap();
        e.set_side_chain(&[eq], Some(kick)).unwrap();
        let mut old = job(&e);
        let (now, end) = (old.effects.clone(), old.passage.end);
        let (same, left_out) = (Logarithms::SAME_EVERYWHERE, Algorithms::LeftOut);
        let p = e.project();
        let settings = p.settings_hash(p.slot(eq).unwrap(), 0, end, left_out);
        let heard = p.detector_hash(kick, 0, end, end, same, left_out);
        let mut hash = Sha256::new();
        hash.update(settings.unwrap());
        hash.update(heard.unwrap());
        let place = old.effects.iter_mut().find(|(id, _)| *id == eq).unwrap();
        place.1 = hash.finalize().into();
        assert_ne!(old.effects, now);
        old.recipe = [7; 32];
        publish(&mut e, old);

        let p = e.project();
        let (passage, segment) = (&p.passages(bass)[0], &p.segments(bass)[0]);
        assert!(p.exact_print(passage, segment).is_none());
        let older = p.older_print(passage, segment, |slot| slot == eq, |_| true);
        assert!(older.is_some());
    }

    /// The same behind Drums and a Sampler, which also have a new sound. The Synth has none.
    #[test]
    fn a_print_with_the_old_sound_of_an_instrument_stands_in() {
        for (number, name, is_new) in [
            (0, "Synth", false),
            (1, "Drums", true),
            (2, "Sampler", true),
        ] {
            let (mut e, track, _) = song(TrackKind::Instrument);
            let device = Device::Instrument {
                number,
                name: name.into(),
            };
            let slot = e.add_slot(track, device, Some(0), None).unwrap();
            let clip = e.add_midi_clip(track, 0, 4 * Q, "").unwrap();
            let source = e.project().clip(clip).unwrap().source;
            let note = crate::NewNote {
                start: 0,
                length: Q,
                key: 60,
                velocity: 100,
                hold: Default::default(),
            };
            e.add_notes(source, &[note]).unwrap();
            let segment = e.project().segments(track).remove(0);
            let mut old = job(&e);
            assert!(matches!(old.passage.sound, PassageSound::Live { .. }));
            let same = Logarithms::SAME_EVERYWHERE;
            let hashes =
                (e.project()).print_hashes(&old.passage, &segment, same, Algorithms::LeftOut);
            let now = old.recipe;
            (old.recipe, old.effects) = hashes.unwrap();
            assert_eq!(old.recipe != now, is_new, "{name}");
            publish(&mut e, old);
            let found = |e: &Editor| {
                let p = e.project();
                let passage = &p.passages(track)[0];
                let exact = p.exact_print(passage, &segment).is_some();
                (
                    exact,
                    p.older_print(passage, &segment, |_| true, |_| true)
                        .is_some(),
                )
            };
            assert_eq!(found(&e), (!is_new, true), "{name}");
            // Another knob of the instrument: nobody has a file of that.
            e.turn_knobs(slot, &[(2000, Some(1.))]).unwrap();
            assert_eq!(found(&e), (false, false), "{name}");
        }
    }

    /// 0.2.13 knew nothing of the song behind the end. An EQ or a Gain with the old knobs sounds
    /// as in that version and has no number, but its curve counts there in the recipe of today.
    #[test]
    fn an_old_print_stands_in_behind_a_curve_and_a_hold() {
        for (first, name, knob) in [(1, "EQ", 301), (0, "Gain", 0)] {
            let (mut e, track, _) = song(TrackKind::Audio);
            let recording = NewRecording {
                file: FileHash([2; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: Some(Bpm::default()),
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "").unwrap();
            let mut add = |effect, name: &str| {
                let name = name.into();
                let device = Device::BuiltIn(crate::BuiltIn { effect, name });
                e.add_slot(track, device, Some(0), None).unwrap()
            };
            let reverb = add(3, "Reverb");
            let first = add(first, name);
            // Freeze is still on behind the region.
            let end = e.project().passages(track)[0].end;
            for (of, points) in [
                ((first, knob), [(0, 0.2), (Q, 0.6)]),
                ((reverb, 20), [(0, 0.), (Q, 1.)]),
            ] {
                e.add_points(Automated::Knob(of.0, of.1), &points).unwrap();
            }
            let mut old = job(&e);
            let same = Logarithms::SAME_EVERYWHERE;
            (old.recipe, old.effects) = (e.project())
                .print_hashes(&old.passage, &old.segment, same, Algorithms::LeftOut)
                .unwrap();
            publish(&mut e, old);
            let p = e.project();
            assert_eq!(p.algorithm(p.slot(first).unwrap()), None);
            let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
            assert!(p.print_end(passage, segment) > end);
            let is_mine = |slot| slot == first || slot == reverb;
            let older = p.older_print(passage, segment, is_mine, |_| true);
            assert!(older.is_some(), "{name}");
        }
    }

    /// Up to 0.2.13, a Sampler had no LFOs, so its sound did not depend on the place in the song.
    #[test]
    fn an_old_print_behind_a_sampler_that_now_goes_with_the_song_stands_in() {
        let (mut e, track, _) = song(TrackKind::Instrument);
        let sampler = Device::Instrument {
            number: 2,
            name: "Sampler".into(),
        };
        let sampler = e.add_slot(track, sampler, Some(0), None).unwrap();
        e.turn_knobs(sampler, &[(7000, Some(0.5))]).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * Q, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let note = crate::NewNote {
            start: 0,
            length: Q,
            key: 60,
            velocity: 100,
            hold: Default::default(),
        };
        e.add_notes(source, &[note]).unwrap();
        let mut old = job(&e);
        assert!(e.project().goes_with_the_song(&old.passage));
        let same = Logarithms::SAME_EVERYWHERE;
        (old.recipe, old.effects) = (e.project())
            .print_hashes(&old.passage, &old.segment, same, Algorithms::LeftOut)
            .unwrap();
        publish(&mut e, old);
        for bar in [0, 1] {
            let p = e.project();
            let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
            assert_eq!(passage.start, bar * 4 * Q);
            assert!(p.exact_print(passage, segment).is_none());
            let older = p.older_print(passage, segment, |_| true, |_| true);
            assert!(older.is_some(), "in bar {}", bar + 1);
            let start = 4 * Q;
            e.move_clips(&[crate::ClipTarget { clip, track, start }])
                .unwrap();
        }
    }

    #[test]
    fn an_old_print_stands_in_when_its_side_chain_also_has_an_old_print() {
        let (mut e, kick, kick_segment) = song(TrackKind::Audio);
        let echo = e.project().slot(kick_segment.through[0]).unwrap();
        let echo = echo.device.clone();
        let pad = e.add_track(TrackKind::Audio, "Pad", None).unwrap();
        e.add_slot(pad, echo, None, None).unwrap();
        for (track, file, effect, name) in [(kick, 2, 5, "Limiter"), (pad, 3, 6, "Gate")] {
            e.add_recording(
                track,
                NewRecording {
                    file: FileHash([file; 32]),
                    frames: 96_000,
                    beat_zero: 0,
                    bpm: Some(Bpm::default()),
                    follow_tempo: false,
                },
                0,
                0,
                "",
            )
            .unwrap();
            let device = Device::BuiltIn(crate::BuiltIn {
                effect,
                name: name.into(),
            });
            e.add_slot(track, device, Some(0), None).unwrap();
        }
        let jobs = |e: &Editor| {
            e.project()
                .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
        };
        let current = |track| {
            jobs(&e)
                .into_iter()
                .find(|job| job.passage.track == track)
                .unwrap()
        };
        let kick_now = current(kick);
        let mut kick_old = kick_now.clone();
        let mut pad_old = current(pad);
        let gate = pad_old.segment.through[0];
        e.set_side_chain(&[gate], Some(kick)).unwrap();
        let same = Logarithms::SAME_EVERYWHERE;
        (kick_old.recipe, kick_old.effects) = e
            .project()
            .print_hashes(
                &kick_old.passage,
                &kick_old.segment,
                same,
                Algorithms::LeftOut,
            )
            .unwrap();
        publish(&mut e, kick_old);
        (pad_old.recipe, pad_old.effects) = e
            .project()
            .print_hashes(
                &pad_old.passage,
                &pad_old.segment,
                same,
                Algorithms::LeftOut,
            )
            .unwrap();
        publish(&mut e, pad_old.clone());

        let p = e.project();
        let (passage, segment) = (&pad_old.passage, &pad_old.segment);
        let older = p
            .older_print(passage, segment, |slot| slot == gate, |_| true)
            .unwrap();
        assert_eq!(older[0].file, FileHash([9; 32]));
        assert!(p.exact_print(passage, segment).is_none());
        assert!(
            p.detector_passages(kick, passage.start, passage.end)
                .is_none()
        );
        let waiting = jobs(&e);
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0], kick_now);

        publish(&mut e, kick_now);
        let p = e.project();
        let key = p
            .detector_passages(kick, passage.start, passage.end)
            .unwrap();
        assert!(key[0].1.is_some());
        assert!(p.exact_print(passage, segment).is_none());
        let jobs = jobs(&e);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].passage.track, pad);
        assert_ne!(jobs[0].recipe, pad_old.recipe);
    }
}
