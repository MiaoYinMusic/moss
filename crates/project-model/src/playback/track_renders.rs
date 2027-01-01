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

#[cfg(test)]
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::RangeInclusive;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::playback::algorithms::{Hashed, SLICING_ALGORITHM};
use crate::playback::instrument_renders::hash_of;
use crate::playback::print_until::PrintUntil;
use crate::project::logarithms::Logarithms;
use crate::project::value::{PrintBirth, PrintPiece};
use crate::{
    AudioSpan, Automated, Bend, Bpm, ChangeId, Clip, ClipId, Curve, Device, FileHash, Fit,
    FlexMode, Motion, PersonId, PrintId, Project, SAMPLE_RATE, Slot, SlotId, Ticks, TrackId,
    TrackKind, VersionId,
};

/// How much of the song counts in the hash of an effect.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Stretch {
    start: Ticks,
    end: Ticks,
    /// How far the song counts behind the end. `None` if only the time up to the end counts, as in
    /// all versions up to 0.2.13.
    behind: Option<PrintUntil>,
    older: Older,
    hashed: Hashed,
}

/// Which print of a strip that steers will do if the one of now is not there.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Older {
    None,
    /// Its owner may have an older Moss, which does not make it again.
    Newest,
    /// The one that a Moss up to 0.2.13 has made. The strip can have a new one meanwhile, but not
    /// yet what it steers.
    OfOldMoss,
}

impl Stretch {
    pub(super) fn to_the_end(start: Ticks, end: Ticks, hashed: Hashed) -> Self {
        Self {
            start,
            end,
            behind: None,
            older: Older::Newest,
            hashed,
        }
    }
}

/// What a print is found by in the project.
///
/// All versions up to 0.2.13 look for this recipe. So a curve counts in it up to the end of the
/// passage, and it says nothing about new sounds of the same devices. Only the hash of the last
/// effect has these, what is heard behind the end, the timing of an earlier side-chain input, and
/// which file has gone in if those versions would take another one. The others stay as those
/// versions expect them where the print stands in for a newer one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PrintKey {
    pub recipe: PrintRecipe,
    pub effects: Vec<EffectHash>,
    /// The last hash is not the common one.
    is_marked: bool,
}

#[derive(Clone, Copy, Debug)]
enum PrintKeyError {
    NotReady,
    SideChain(TrackId),
}

/// So many bytes of the last hash stay the common ones. By these, whoever has the last effect but
/// lacks another one can tell whether it is in an older print as it is set now.
const COMMON: usize = 16;

/// What all of `heard` makes of the last hash.
fn marked(common: [u8; 32], heard: &[[u8; 32]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"moss print as it is heard 1");
    heard.iter().for_each(|it| hash.update(it));
    let mut last = common;
    last[COMMON..].copy_from_slice(&hash.finalize()[COMMON..]);
    last
}

/// What goes into a print.
struct Origin<'a> {
    /// The file that goes in. `None` if that is the passage itself.
    input: Option<&'a Print>,
    /// It is as everything is now.
    is_exact: bool,
    /// `input`, unless the hashes in it are the common ones of now. What is made from it is known
    /// by the hashes in it. So nobody makes the same again as long as no other file goes in.
    known: Option<&'a Print>,
    /// For each effect through the segment, how far its file follows the song.
    stretches: Vec<PrintUntil>,
}

impl Origin<'_> {
    fn new() -> Self {
        Self {
            input: None,
            is_exact: true,
            known: None,
            stretches: Vec::new(),
        }
    }

    fn extend(&mut self, project: &Project, passage: &Passage, segment: &Segment) {
        let behind = project.print_until(passage, segment, self.input);
        self.stretches.resize(segment.through.len(), behind);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PrintLogarithms {
    SameEverywhere,
    OfTheSystem,
}

impl PrintLogarithms {
    fn values(self) -> Logarithms {
        match self {
            Self::SameEverywhere => Logarithms::SAME_EVERYWHERE,
            Self::OfTheSystem => Logarithms::OF_THE_SYSTEM,
        }
    }
}

type EffectHashInput = (SlotId, Stretch, PrintLogarithms);
type EffectHashResult = Result<[u8; 32], PrintKeyError>;

/// Raw effect hashes for one passage. A file's own hashes can replace some of these when building
/// a key.
#[derive(Default)]
struct EffectHashes(Option<HashMap<EffectHashInput, EffectHashResult>>);

impl EffectHashes {
    fn new(reuse: bool) -> Self {
        Self(reuse.then(HashMap::new))
    }

    fn get(
        &mut self,
        project: &Project,
        slot: &Slot,
        mut stretch: Stretch,
        mut logarithms: PrintLogarithms,
    ) -> EffectHashResult {
        let Some(hashes) = &mut self.0 else {
            return project.effect_hash(slot, stretch, logarithms.values());
        };
        // Only the detector uses these, so exact and fallback lookups can share a hash otherwise.
        if slot.side_chain.is_none() {
            stretch.older = Older::None;
            logarithms = PrintLogarithms::SameEverywhere;
        }
        *hashes
            .entry((slot.id, stretch, logarithms))
            .or_insert_with(|| project.effect_hash(slot, stretch, logarithms.values()))
    }
}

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

/// Reuse effect hashes while looking for files of one passage in one project view.
pub struct PassagePrints<'a, 'p> {
    project: &'a Project,
    passage: &'p Passage,
    hashes: EffectHashes,
}

impl<'a, 'p> PassagePrints<'a, 'p> {
    fn new(project: &'a Project, passage: &'p Passage, reuse: bool) -> Self {
        Self {
            project,
            passage,
            hashes: EffectHashes::new(reuse),
        }
    }

    /// The print behind `segment`, as everything is now.
    pub fn exact(&mut self, segment: &Segment) -> Option<&'a Print> {
        let origin = self.project.origin(self.passage, segment, &mut self.hashes);
        let (print, _) = self
            .project
            .exact(self.passage, segment, &origin, &mut self.hashes)?;
        Some(print)
    }

    /// An older print that can stand in. See [`Project::older_print`].
    pub fn older(
        &mut self,
        segment: &Segment,
        must_fit: impl Fn(SlotId) -> bool,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<Vec<Printed>> {
        self.project
            .older_print_with(self.passage, segment, &must_fit, &is_here, &mut self.hashes)
    }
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

#[cfg(test)]
thread_local! {
    pub(crate) static EFFECT_HASH_RUNS: Cell<Option<(SlotId, usize)>> = const { Cell::new(None) };
}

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
    pub(crate) key: PrintKey,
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

/// Prints, found by what they were made from. In each index the newest comes last.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Prints {
    all: BTreeMap<PrintId, (ChangeId, Print)>,
    by_recipe: BTreeMap<PrintRecipe, Vec<PrintId>>,
    /// By the last effect. The newest last.
    by_effect: BTreeMap<SlotId, Vec<PrintId>>,
    /// The frames of the longest one.
    longest: u64,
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
        let clips = self.played_on(track);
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
                if let PassageSound::Notes { rings, fit, .. } = &mut kept.sound
                    && let PassageSound::Notes {
                        rings: next_rings,
                        fit: next_fit,
                        ..
                    } = next.sound
                {
                    *rings |= next_rings;
                    if *fit == Fit::Pinned && matches!(next_fit, Fit::Exact | Fit::Uncut) {
                        *fit = next_fit;
                    }
                }
            }
            joins
        });
        passages.sort_by_key(|passage| (passage.start, passage.end));
        passages
    }

    /// What the file behind `segment` is made of if somebody makes it now, as a hash. `None` if
    /// that is not known yet.
    ///
    /// It is the same for copies in the same place of a bar, except of what
    /// [goes with the song](Self::goes_with_the_song), and unless something moves right behind
    /// them.
    pub fn print_recipe(&self, passage: &Passage, segment: &Segment) -> Option<PrintRecipe> {
        let mut hashes = EffectHashes::new(segment.before > 0);
        let origin = self.origin(passage, segment, &mut hashes);
        let with = PrintLogarithms::SameEverywhere;
        let key = self
            .print_key(passage, segment, &origin, Older::Newest, with, &mut hashes)
            .ok()?;
        self.recipe_with(passage, &key.effects, Hashed::Stored)
    }

    /// The print that goes in if somebody makes that file now. `None` if that is the passage
    /// itself, or if it is not there yet.
    pub fn print_input(&self, passage: &Passage, segment: &Segment) -> Option<&Print> {
        let mut hashes = EffectHashes::new(segment.before > 0);
        self.origin(passage, segment, &mut hashes).input
    }

    /// Each effect is only in the file of its own segment, and that follows the song up to a moment
    /// behind the file that goes in.
    fn origin(
        &self,
        passage: &Passage,
        segment: &Segment,
        hashes: &mut EffectHashes,
    ) -> Origin<'_> {
        let mut origin = Origin::new();
        if segment.before > 0 {
            let segments = self.segments(passage.track);
            let earlier = segments
                .iter()
                .take_while(|s| s.through.len() <= segment.before);
            for before in earlier {
                origin.extend(self, passage, before);
                let exact = self.exact(passage, before, &origin, hashes);
                self.keep_input(passage, before, &mut origin, exact, hashes);
            }
        }
        origin.extend(self, passage, segment);
        origin
    }

    fn keep_input<'a>(
        &'a self,
        passage: &Passage,
        segment: &Segment,
        origin: &mut Origin<'a>,
        exact: Option<(&'a Print, bool)>,
        hashes: &mut EffectHashes,
    ) {
        origin.is_exact = exact.is_some();
        let is_common = exact.is_some_and(|(_, is_marked)| !is_marked);
        origin.input = exact
            .map(|(print, _)| print)
            .or_else(|| self.common_print(passage, segment, hashes, |_| true));
        origin.known = origin.input.filter(|_| !is_common);
    }

    /// The key of a print in which each effect hears so much of the song.
    fn print_key(
        &self,
        passage: &Passage,
        segment: &Segment,
        origin: &Origin<'_>,
        older: Older,
        logarithms: PrintLogarithms,
        hashes: &mut EffectHashes,
    ) -> Result<PrintKey, PrintKeyError> {
        let mut effects = self.common_effects(
            passage,
            segment,
            Hashed::Stored,
            Older::Newest,
            logarithms,
            hashes,
        )?;
        let recipe = self
            .recipe_with(passage, &effects, Hashed::Stored)
            .ok_or(PrintKeyError::NotReady)?;
        let slots = segment.through.iter().zip(&origin.stretches);
        let heard = slots.map(|(&id, &behind)| {
            let stretch = Stretch {
                behind: Some(behind),
                older,
                ..Stretch::to_the_end(passage.start, passage.end, Hashed::Now)
            };
            let slot = self.slot(id).ok_or(PrintKeyError::NotReady)?;
            hashes.get(self, slot, stretch, logarithms)
        });
        let mut heard = heard.collect::<Result<Vec<_>, _>>()?;
        let known = origin
            .known
            .filter(|_| older != Older::None || origin.is_exact);
        if let Some(known) = known {
            let in_file = heard.iter_mut().zip(&known.effects);
            in_file.for_each(|(it, (_, old))| *it = *old);
        } else if let Some(algorithm) = passage.slicing_algorithm() {
            // When a preceding print goes in, its hashes already say which sound it has.
            heard.push(Sha256::digest(algorithm).into());
        }
        let behind = origin.stretches.last().copied();
        heard.extend(behind.and_then(|behind| self.clock_behind(passage, behind.clock)));
        let is_marked = !effects.iter().map(|(_, hash)| hash).eq(&heard);
        if is_marked {
            let last = &mut effects.last_mut().ok_or(PrintKeyError::NotReady)?.1;
            *last = marked(*last, &heard);
        }
        Ok(PrintKey {
            recipe,
            effects,
            is_marked,
        })
    }

    /// Where the song plays on behind the end, its tempo and its time signatures do so, too. The
    /// recipe has them up to the end. `None` if none begins behind it.
    fn clock_behind(&self, passage: &Passage, end: Ticks) -> Option<[u8; 32]> {
        if end <= passage.end {
            return None;
        }
        let tempo = self.tempo.changes_from(passage.end);
        let tempo = tempo.take_while(|it| it.0 < end);
        let tempo = tempo.map(|(at, bpm)| (at - passage.start, bpm.get().to_bits()));
        let signatures = self.bars().signatures_from(passage.end);
        let signatures = signatures.take_while(|it| it.0 < end);
        let signatures = signatures.map(|(at, it)| (at - passage.start, it.beats(), it.unit()));
        let clock: (Vec<_>, Vec<_>) = (tempo.collect(), signatures.collect());
        if clock.0.is_empty() && clock.1.is_empty() {
            return None;
        }
        Some(Sha256::digest(postcard::to_stdvec(&clock).ok()?).into())
    }

    fn common_effects(
        &self,
        passage: &Passage,
        segment: &Segment,
        hashed: Hashed,
        older: Older,
        logarithms: PrintLogarithms,
        hashes: &mut EffectHashes,
    ) -> Result<Vec<EffectHash>, PrintKeyError> {
        let stretch = Stretch {
            older,
            ..Stretch::to_the_end(passage.start, passage.end, hashed)
        };
        let hash = |id: &SlotId| {
            let slot = self.slot(*id).ok_or(PrintKeyError::NotReady)?;
            let hash = hashes.get(self, slot, stretch, logarithms)?;
            Ok((*id, hash))
        };
        segment.through.iter().map(hash).collect()
    }

    fn recipe_with(
        &self,
        passage: &Passage,
        effects: &[EffectHash],
        hashed: Hashed,
    ) -> Option<PrintRecipe> {
        let (start, end) = (passage.start, passage.end);
        let bar = self.bars().at(start);
        let signature =
            |(at, it): (Ticks, crate::TimeSignature)| (at - start, it.beats(), it.unit());
        let later = self.bars().signatures();
        let later = later.filter(|(at, _)| (start + 1..end).contains(at));
        let first = std::iter::once((bar.start, bar.signature));
        let ingredients = Ingredients {
            pieces: self.hashed_pieces(passage, hashed)?,
            length: end - start,
            bpm: self.tempo.bpm_at(start as f64).get().to_bits(),
            signatures: first.chain(later).map(signature).collect(),
            effects: effects.iter().map(|(_, hash)| *hash).collect(),
        };
        let mut hash = Sha256::new();
        // Another number if prints become better, and everything is printed again.
        hash.update(b"moss print 1\0");
        hash.update(postcard::to_stdvec(&ingredients).ok()?);
        self.tempo.from(start, end).hash_changes(&mut hash);
        Some(hash.finalize().into())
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
        let clip = self.played(*passage.clips.first()?, passage.track)?;
        let is_live =
            job.input.is_none() && clip.sound_from == passage.track && owner == job.segment.owner;
        is_live.then(|| self.performance_of_passage(passage, zero))?
    }

    fn performance_of_passage(&self, passage: &Passage, zero: Ticks) -> Option<crate::Performance> {
        let mut clip = self.played(*passage.clips.first()?, passage.track)?.clone();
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

    pub(super) fn hashed_pieces(&self, passage: &Passage, hashed: Hashed) -> Option<Vec<Piece>> {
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
                // Nothing did so up to 0.2.13. That version would play the file of one place in all
                // others, too, and not say so. So it must not find it.
                if hashed != Hashed::Old && self.goes_with_the_song(passage) {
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

    /// The very files used by the recipe, of what begins before `end`. `None` if one of them is not
    /// there yet: something else must not get into a permanent file for somebody else. Only for a
    /// print that differs in what is behind its end, or in the algorithm of a device, the newest
    /// one stands in.
    ///
    /// An instrument of Moss plays its own notes. Those that sound at `start`
    /// already are struck there, as at the left edge of a region.
    pub fn detector_passages(
        &self,
        id: TrackId,
        start: Ticks,
        end: Ticks,
    ) -> Option<Vec<(Passage, Option<Printed>)>> {
        let print_of = |p: &Passage, s: &Segment| {
            let exact = self.exact_print(p, s);
            exact.or_else(|| self.common_print(p, s, &mut EffectHashes::default(), |_| true))
        };
        self.detector_passages_with(id, start, end, &print_of).ok()
    }

    fn detector_passages_with<'a>(
        &'a self,
        id: TrackId,
        start: Ticks,
        end: Ticks,
        print_of: &impl Fn(&Passage, &Segment) -> Option<&'a Print>,
    ) -> Result<Vec<(Passage, Option<Printed>)>, TrackId> {
        if let Some((source, pair)) = self.track(id).ok_or(id)?.input {
            // The bus starts with the instrument file, before the main strip's inserts.
            let mut inputs = Vec::new();
            for (mut p, _) in self.detector_passages_with(source, start, end, print_of)? {
                if let PassageSound::Notes { version, .. } = p.sound
                    && self
                        .version(version)
                        .ok_or(source)?
                        .outputs
                        .contains_key(&pair)
                {
                    p.track = id;
                    inputs.push((p, None));
                }
            }
            return Ok(inputs);
        }
        let segments = self.segments(id);
        for clip in self.played_on(id).filter(|c| {
            !c.muted && c.kind == TrackKind::Instrument && c.start < end && c.repeats_until > start
        }) {
            // Every computer plays the instruments of Moss, and nobody makes a file of
            // a track without an instrument.
            if clip.pinned.is_none() && self.first_segment(clip.sound_from).is_empty() {
                continue;
            }
            for (a, _) in clip.passes().filter(|(a, b)| *a < end && *b > start) {
                let (_, fit) = self.version_at(clip, a).ok_or(clip.sound_from)?;
                if !fit.is_right() {
                    return Err(clip.sound_from);
                }
            }
        }
        let mut found = Vec::new();
        for mut p in self.passages(id).into_iter().filter(|p| p.start < end) {
            let mut own_end = p.end;
            if let PassageSound::Notes {
                version,
                zero,
                rings,
                ..
            } = p.sound
            {
                let v = self.version(version).ok_or(id)?;
                if rings {
                    let frames = v.frames as f64 - v.beat_zero as f64;
                    let rings_until = zero + self.tempo.after_frames(zero, frames).ceil() as Ticks;
                    own_end = own_end.max(rings_until);
                }
            }
            let ends = |frames: u64| {
                let ticks = self.tempo.after_frames(p.start, frames as f64).ceil() as Ticks;
                p.start.saturating_add(ticks).max(p.end)
            };
            // To look for a print takes a while, and most passages have died away long ago.
            if own_end.max(ends(self.prints.longest)) <= start {
                continue;
            }
            let print = segments.last().and_then(|s| print_of(&p, s));
            if print.map_or(own_end, |print| ends(print.frames)) <= start {
                continue;
            }
            if !segments.is_empty() && print.is_none() {
                return Err(id);
            }
            let placed = print.map(|print| self.placed(&p, print));
            if placed.is_none() && matches!(p.sound, PassageSound::Live { .. }) {
                p.start = p.start.max(start);
            }
            found.push((p, placed));
        }
        Ok(found)
    }

    /// What begins to play at the end or later is not in the print, unless an effect holds a sound
    /// there. So as a rule only the curves count behind it.
    fn detector_hash(
        &self,
        source: TrackId,
        stretch: Stretch,
        logarithms: Logarithms,
    ) -> EffectHashResult {
        let Stretch {
            start,
            older,
            hashed,
            ..
        } = stretch;
        let end = stretch.behind.map_or(stretch.end, |behind| behind.begins);
        let print_of = |p: &Passage, s: &Segment| {
            let of_old_moss = (older == Older::OfOldMoss).then(|| self.print_of_old_moss(p, s));
            if let Some(print) = of_old_moss.flatten() {
                return Some(print);
            }
            if hashed == Hashed::Old {
                return self.print_by(p, s, hashed, older, &mut EffectHashes::default(), |_| true);
            }
            let exact = stretch.behind.and_then(|_| self.exact_print(p, s));
            let common = || self.common_print(p, s, &mut EffectHashes::default(), |_| true);
            exact.or_else(|| (older != Older::None).then(common)?)
        };
        let mut hash = Sha256::new();
        hash.update(b"side chain 1");
        hash.update(source.raw().to_le_bytes());
        let receiving_bpm = stretch.behind.map(|_| self.tempo.bpm_at(start as f64));
        let tracks = self.inputs([source], |slot| self.hashed_side_chain(slot, hashed));
        for &id in &tracks {
            let t = self.track(id).ok_or(PrintKeyError::NotReady)?;
            self.hash_route(id, &tracks, stretch, logarithms, &mut hash)
                .ok_or(PrintKeyError::NotReady)?;
            let passages = self
                .detector_passages_with(id, start, end, &print_of)
                .map_err(PrintKeyError::SideChain)?;
            for (p, print) in passages {
                hash.update((p.start - start).to_le_bytes());
                if let Some(receiving_bpm) = receiving_bpm
                    && p.start < start
                {
                    // The ticks alone do not tell how far the source file has played at `start`.
                    let bpm = self.tempo.bpm_at(p.start as f64);
                    let changes = self.tempo.changes_between(p.start, start);
                    let count = changes.len();
                    if bpm != receiving_bpm || count > 0 {
                        hash.update(b"side chain lead-in");
                        hash.update(bpm.get().to_le_bytes());
                        hash.update((count as u64).to_le_bytes());
                        for (tick, bpm) in changes {
                            hash.update((tick - p.start).to_le_bytes());
                            hash.update(bpm.get().to_le_bytes());
                        }
                    }
                }
                if let Some(print) = print {
                    hash.update(print.file.0);
                    hash.update(print.gain.to_le_bytes());
                } else {
                    let pieces = self
                        .hashed_pieces(&p, hashed)
                        .ok_or(PrintKeyError::NotReady)?;
                    hash.update(postcard::to_stdvec(&pieces).map_err(|_| PrintKeyError::NotReady)?);
                    if hashed == Hashed::Now
                        && let Some(algorithm) = p.slicing_algorithm()
                    {
                        hash.update(algorithm);
                    }
                    if let PassageSound::Notes { version, .. } = p.sound {
                        let v = self.version(version).ok_or(PrintKeyError::NotReady)?;
                        let file = match t.input {
                            Some((_, pair)) => {
                                *v.outputs.get(&pair).ok_or(PrintKeyError::NotReady)?
                            }
                            None => v.file,
                        };
                        hash.update(file.0);
                        hash.update(v.gain.to_le_bytes());
                    }
                }
            }
            for slot in self.detector_effects(id) {
                hash.update(
                    self.settings_hash(slot, stretch)
                        .ok_or(PrintKeyError::NotReady)?,
                );
                let source = self.hashed_side_chain(slot, hashed);
                hash.update(source.map_or(0, TrackId::raw).to_le_bytes());
            }
        }
        Ok(hash.finalize().into())
    }

    /// How a strip gets into those of `tracks` that it plays into. Its mute counts for all that
    /// hear it, and its fader only where its sound goes through that.
    pub(super) fn hash_route(
        &self,
        id: TrackId,
        tracks: &BTreeSet<TrackId>,
        stretch: Stretch,
        logarithms: Logarithms,
        hash: &mut Sha256,
    ) -> Option<()> {
        let t = self.track(id)?;
        hash.update(id.raw().to_le_bytes());
        let mut level = |of| {
            if let Some(curve) = self.heard_curve(of) {
                let course = course(curve, stretch, logarithms);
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

    fn effect_hash(
        &self,
        slot: &Slot,
        stretch: Stretch,
        logarithms: Logarithms,
    ) -> EffectHashResult {
        #[cfg(test)]
        if let Some((id, count)) = EFFECT_HASH_RUNS.get()
            && id == slot.id
        {
            EFFECT_HASH_RUNS.set(Some((id, count + 1)));
        }
        let settings = self
            .settings_hash(slot, stretch)
            .ok_or(PrintKeyError::NotReady)?;
        let Some(source) = self.hashed_side_chain(slot, stretch.hashed) else {
            return Ok(settings);
        };
        let mut hash = Sha256::new();
        hash.update(settings);
        hash.update(self.detector_hash(source, stretch, logarithms)?);
        Ok(hash.finalize().into())
    }

    pub(super) fn settings_hash(&self, slot: &Slot, stretch: Stretch) -> Option<[u8; 32]> {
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
                if stretch.hashed == Hashed::Old {
                    for (_, zone) in self.zones(slot.id) {
                        hash.update(postcard::to_stdvec(zone).ok()?);
                    }
                } else {
                    self.hash_sounds(slot.id, &mut hash)?;
                }
            }
            Device::BuiltIn(effect) => {
                hash.update(b"moss");
                hash.update(effect.effect.to_le_bytes());
                hash.update(hash_of(&slot.knobs).0);
            }
        }
        // To ask an EQ for it takes as long as many curves.
        if stretch.hashed == Hashed::Now
            && let Some(number) = self.algorithm(slot)
        {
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
            let course = course(curve, stretch, Logarithms::SAME_EVERYWHERE);
            for (tick, value, _) in &course {
                hash.update(tick.to_le_bytes());
                hash.update(value.to_bits().to_le_bytes());
            }
            hash_bends(&mut hash, &course);
            hash.update(Ticks::MAX.to_le_bytes());
        }
        Some(hash.finalize().into())
    }

    /// What a Sampler plays. Up to 0.2.13, it had only the zones.
    fn hash_sounds(&self, slot: SlotId, hash: &mut Sha256) -> Option<()> {
        for sound in self.sounds(slot) {
            if let Some(of) = sound.turn_of {
                hash.update(b"turn");
                // Where that zone is among all, because a copy has other ids.
                let place = self.sounds(slot).position(|it| it.id == of)?;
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
        Some(())
    }

    pub fn print(&self, id: PrintId) -> Option<&Print> {
        self.prints.all.get(&id).map(|(_, print)| print)
    }

    /// Look for prints of the same passage without hashing its effects again at each lookup.
    pub fn prints_for<'p>(&self, passage: &'p Passage) -> PassagePrints<'_, 'p> {
        PassagePrints::new(self, passage, true)
    }

    /// The print of a passage behind `segment`, as everything is now.
    pub fn exact_print(&self, passage: &Passage, segment: &Segment) -> Option<&Print> {
        PassagePrints::new(self, passage, segment.before > 0).exact(segment)
    }

    fn exact(
        &self,
        passage: &Passage,
        segment: &Segment,
        origin: &Origin<'_>,
        hashes: &mut EffectHashes,
    ) -> Option<(&Print, bool)> {
        let mut accepted = self.accepted_logarithms(segment).iter();
        accepted.find_map(|&with| {
            let key = self
                .print_key(passage, segment, origin, Older::None, with, hashes)
                .ok()?;
            let print = self.print_with(&key, self.pinned_notes_file(passage))?;
            Some((print, key.is_marked))
        })
    }

    /// The newest one for the pinned file, if any, or for the recipe. Its slots may be those
    /// of a copy on another track.
    fn print_with(&self, key: &PrintKey, pinned: Option<FileHash>) -> Option<&Print> {
        let last = key.effects.last().map(|(_, hash)| hash);
        let prints = self.prints_of(key.recipe);
        let matching = prints.filter(|print| print.effects.last().map(|(_, hash)| hash) == last);
        Self::prefer_pinned(matching, pinned)
    }

    fn pinned_notes_file(&self, passage: &Passage) -> Option<FileHash> {
        match passage.sound {
            PassageSound::Notes {
                version,
                fit: Fit::Pinned,
                ..
            } => self.version(version).map(|version| version.file),
            _ => None,
        }
    }

    fn prefer_pinned<'a>(
        mut prints: impl Iterator<Item = &'a Print>,
        pinned: Option<FileHash>,
    ) -> Option<&'a Print> {
        let newest = prints.next()?;
        if let Some(file) = pinned {
            let matches = |print: &Print| print.pieces.first().is_some_and(|p| p.file == file);
            if !matches(newest) {
                return prints.find(|print| matches(print)).or(Some(newest));
            }
        }
        Some(newest)
    }

    /// The newest print that may have another sound only behind the end of the passage, or because
    /// it was made with an older algorithm. Up to 0.2.13, Moss takes such a print for exact.
    fn common_print(
        &self,
        passage: &Passage,
        segment: &Segment,
        hashes: &mut EffectHashes,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<&Print> {
        self.common_hashes(segment)
            .iter()
            .copied()
            .find_map(|hashed| {
                self.print_by(passage, segment, hashed, Older::Newest, hashes, &is_here)
            })
    }

    /// The same, but made when the strips that steer it still had the prints of an old Moss.
    fn print_from_old_moss(
        &self,
        passage: &Passage,
        segment: &Segment,
        hashes: &mut EffectHashes,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<&Print> {
        let mut slots = segment.through.iter().filter_map(|id| self.slot(*id));
        if !slots.any(|slot| slot.side_chain.is_some()) {
            return None;
        }
        self.common_hashes(segment)
            .iter()
            .copied()
            .find_map(|hashed| {
                self.print_by(passage, segment, hashed, Older::OfOldMoss, hashes, &is_here)
            })
    }

    /// The newest print of this passage in which nothing counts that 0.2.13 does not know.
    fn print_of_old_moss(&self, passage: &Passage, segment: &Segment) -> Option<&Print> {
        let (hashed, older) = (Hashed::Old, Older::OfOldMoss);
        let mut accepted = self.accepted_logarithms(segment).iter();
        let mut hashes = EffectHashes::default();
        accepted.find_map(|&logarithms| {
            let effects = self
                .common_effects(passage, segment, hashed, older, logarithms, &mut hashes)
                .ok()?;
            self.print_with(
                &PrintKey {
                    recipe: self.recipe_with(passage, &effects, hashed)?,
                    effects,
                    is_marked: false,
                },
                None,
            )
        })
    }

    /// The newest print with this stored recipe.
    fn print_by(
        &self,
        passage: &Passage,
        segment: &Segment,
        hashed: Hashed,
        older: Older,
        hashes: &mut EffectHashes,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<&Print> {
        let mut accepted = self.accepted_logarithms(segment).iter();
        accepted.find_map(|&logarithms| {
            let effects = self
                .common_effects(passage, segment, hashed, older, logarithms, hashes)
                .ok()?;
            let recipe = self.recipe_with(passage, &effects, hashed)?;
            let prints = self.prints_of(recipe).filter(|print| is_here(print.file));
            Self::prefer_pinned(prints, self.pinned_notes_file(passage))
        })
    }

    /// How the effects may be hashed in a print that stands in. Only where 0.2.13 and this version
    /// can differ, there are two ways.
    fn common_hashes(&self, segment: &Segment) -> &'static [Hashed] {
        let mut slots = segment.through.iter().filter_map(|id| self.slot(*id));
        let differs = slots.any(|slot| {
            slot.side_chain.is_some() || matches!(slot.device, Device::Instrument { number: 2, .. })
        });
        match differs {
            true => &[Hashed::Stored, Hashed::Old],
            false => &[Hashed::Stored],
        }
    }

    /// The newest first.
    fn prints_of(&self, recipe: PrintRecipe) -> impl Iterator<Item = &Print> {
        let prints = self.prints.by_recipe.get(&recipe);
        let prints = prints.into_iter().flatten().rev();
        prints.filter_map(|id| self.print(*id))
    }

    /// How the levels that a side chain hears may have been calculated in a print that still
    /// fits: the faders and sends of the tracks that go to its bus. Up to 0.2.12, Moss took
    /// the logarithms of the system. So what a Mac has printed stays right on a Mac. Another
    /// system cannot repeat them. The few that differ stay outdated there, as they were
    /// before, until something else makes the Mac print them again.
    fn accepted_logarithms(&self, segment: &Segment) -> &'static [PrintLogarithms] {
        const ALL: [PrintLogarithms; 2] = [
            PrintLogarithms::SameEverywhere,
            PrintLogarithms::OfTheSystem,
        ];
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

    /// An older print that may stand in. If only what is heard behind the end differs, or the
    /// algorithm of a device, it is the whole one: until the owner of the last effect has a new
    /// Moss, too, there is no other print, and without one nobody else would hear that effect.
    /// Otherwise it is parts of one: the same recordings through the
    /// same effects, but trimmed in another way or with other settings. Effects for
    /// which `must_fit` must have the settings of now, because this computer could
    /// play them right.
    pub fn older_print(
        &self,
        passage: &Passage,
        segment: &Segment,
        must_fit: impl Fn(SlotId) -> bool,
        is_here: impl Fn(FileHash) -> bool,
    ) -> Option<Vec<Printed>> {
        PassagePrints::new(self, passage, false).older(segment, must_fit, is_here)
    }

    fn older_print_with(
        &self,
        passage: &Passage,
        segment: &Segment,
        must_fit: &impl Fn(SlotId) -> bool,
        is_here: &impl Fn(FileHash) -> bool,
        hashes: &mut EffectHashes,
    ) -> Option<Vec<Printed>> {
        let found = self.older_print_of(passage, segment, must_fit, is_here, hashes);
        found.or_else(|| {
            // A part has just got a file of its own, and the effects have only heard
            // the whole source yet.
            let PassageSound::Notes { zero, gain_db, .. } = passage.sound else {
                return None;
            };
            let clip = self.played(*passage.clips.first()?, passage.track)?;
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
            self.older_print_of(&passage, segment, must_fit, is_here, hashes)
        })
    }

    fn older_print_of(
        &self,
        passage: &Passage,
        segment: &Segment,
        must_fit: impl Fn(SlotId) -> bool,
        is_here: impl Fn(FileHash) -> bool,
        hashes: &mut EffectHashes,
    ) -> Option<Vec<Printed>> {
        let whole = self.common_print(passage, segment, hashes, &is_here);
        if let Some(print) =
            whole.or_else(|| self.print_from_old_moss(passage, segment, hashes, &is_here))
        {
            return Some(vec![self.placed(passage, print)]);
        }
        // A stale print would hide somebody's new notes. Play them live.
        if matches!(passage.sound, PassageSound::Live { .. }) {
            return None;
        }
        let candidates = self.prints.by_effect.get(segment.through.last()?)?;
        let pieces = self.pieces(passage)?;
        // A partial print could contain another input across a junction,
        // or read a reversed recording from the wrong end.
        let whole = matches!(&passage.sound, PassageSound::Audio(spans) if spans.iter().any(|s|
            s.reversed || s.cross_in != crate::FadeType::Out || s.cross_out != crate::FadeType::Out));
        let accepted = self.accepted_logarithms(segment);
        let mut now = HashMap::new();
        for id in segment.through.iter().filter(|id| must_fit(**id)) {
            let slot = self.slot(*id)?;
            let mut matching = Vec::new();
            for &hashed in self.common_hashes(segment) {
                let within = Stretch::to_the_end(passage.start, passage.end, hashed);
                for with in accepted {
                    // A detector may have a print for only one of these recipes.
                    matching.extend(hashes.get(self, slot, within, *with).ok());
                }
            }
            now.insert(*id, matching);
        }
        let candidates = candidates.iter().rev().filter_map(|id| self.print(*id));
        // Far back, there is nothing that anybody remembers.
        candidates.take(500).find_map(|print| {
            let effects = print.effects.iter();
            // The rest of the last one can say more.
            let is_as_now = |hash: &[u8; 32], now: &Vec<[u8; 32]>| {
                now.iter().any(|now| now[..COMMON] == hash[..COMMON])
            };
            let fits = effects.clone().map(|(id, _)| id).eq(&segment.through)
                && effects
                    .clone()
                    .all(|(id, hash)| now.get(id).is_none_or(|now| is_as_now(hash, now)));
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
        self.print_jobs_with_blockers(
            me,
            can_run,
            is_online,
            is_wanted_again,
            &mut BTreeMap::new(),
        )
    }

    /// Also finds which track needs a render first, for the tracks in `blockers`.
    pub fn print_jobs_with_blockers(
        &self,
        me: PersonId,
        can_run: impl Fn(&Device) -> bool,
        is_online: impl Fn(PersonId) -> bool,
        is_wanted_again: impl Fn(TrackId, &PrintRecipe) -> bool,
        blockers: &mut BTreeMap<TrackId, Option<TrackId>>,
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
                // Copies share a print. Two files for the same recipe would keep replacing it.
                let notes_file = match passage.sound {
                    PassageSound::Notes { version, fit, .. } if fit != Fit::Pinned => self
                        .version(version)
                        .filter(|v| self.versions.by_recipe.get(&v.recipe.full) == Some(&version))
                        .map(|v| v.file),
                    _ => None,
                };
                let used_older_notes = |print: &Print| {
                    print
                        .pieces
                        .first()
                        .zip(notes_file)
                        .is_some_and(|(piece, file)| piece.file != file)
                };
                let mut origin = Origin::new();
                let mut hashes = EffectHashes::new(true);
                // A new file of the same notes goes through one segment after the other.
                let mut waits_for_notes = false;
                for (index, segment) in segments.iter().enumerate() {
                    origin.extend(self, &passage, segment);
                    let with = PrintLogarithms::SameEverywhere;
                    let key = match self.print_key(
                        &passage,
                        segment,
                        &origin,
                        Older::Newest,
                        with,
                        &mut hashes,
                    ) {
                        Ok(key) => key,
                        Err(error) => {
                            if let PrintKeyError::SideChain(source) = error
                                && let Some(blocker) = blockers.get_mut(track)
                            {
                                blocker.get_or_insert(source);
                            }
                            break;
                        }
                    };
                    let Some(recipe) = self.recipe_with(&passage, &key.effects, Hashed::Stored)
                    else {
                        break;
                    };
                    let is_mine = is_mine(segment);
                    // One that has older files in it is not exact, but nobody can make a better one.
                    let has_next = index + 1 < segments.len();
                    let found = self.print_with(&key, self.pinned_notes_file(&passage));
                    let exact = if found.is_none() || has_next {
                        self.exact(&passage, segment, &origin, &mut hashes)
                    } else {
                        None
                    };
                    let current = exact.map(|(print, _)| print).or(found);
                    let needs_new_input = !waits_for_notes && current.is_some_and(used_older_notes);
                    if is_mine
                        && (current.is_none()
                            || needs_new_input
                            || is_wanted_again(*track, &recipe))
                    {
                        if planned.insert(recipe) {
                            jobs.push(PrintJob {
                                tempo: self.tempo.from(passage.start, passage.end),
                                passage: passage.clone(),
                                segment: segment.clone(),
                                input: origin.input.map(|print| print.id),
                                recipe,
                                key,
                            });
                        }
                        break;
                    }
                    // Whoever comes later in the strip waits for this one. But its owner may have
                    // an older Moss, which does not make it again for what is behind the end, or
                    // for another file of the same notes.
                    if has_next {
                        self.keep_input(&passage, segment, &mut origin, exact, &mut hashes);
                        if current.is_none() && origin.input.is_none() {
                            break;
                        }
                        waits_for_notes = origin.input.is_some_and(used_older_notes);
                    }
                }
            }
        }
        // A new file of a strip that steers comes first if it is made here, too.
        jobs.retain(|job| {
            let Some(source) = self.steered_by(job, &planned) else {
                return true;
            };
            if let Some(blocker) = blockers.get_mut(&job.passage.track) {
                blocker.get_or_insert(source);
            }
            false
        });
        jobs.sort_by_key(|job| job.passage.start);
        jobs
    }

    /// The track that steers these effects and has a newer file `planned`.
    fn steered_by(&self, job: &PrintJob, planned: &HashSet<PrintRecipe>) -> Option<TrackId> {
        let (passage, segment) = (&job.passage, &job.segment);
        let input = job.input.and_then(|id| self.print(id));
        let end = self.print_until(passage, segment, input).begins;
        self.detector_tracks(segment).into_iter().find(|&id| {
            let segments = self.segments(id);
            let found = self.detector_passages(id, passage.start, end);
            let mut steers = found
                .into_iter()
                .flatten()
                .filter(|(_, print)| print.is_some());
            steers.any(|(passage, _)| {
                let mut recipes = segments.iter().map(|it| self.print_recipe(&passage, it));
                recipes.any(|recipe| recipe.is_some_and(|recipe| planned.contains(&recipe)))
            })
        })
    }

    /// Whether nobody is about to replace the file that goes in.
    fn is_settled(&self, passage: &Passage, is_online: impl Fn(PersonId) -> bool) -> bool {
        let PassageSound::Notes { fit, .. } = passage.sound else {
            return true;
        };
        let mut clips = passage
            .clips
            .iter()
            .filter_map(|clip| self.played(*clip, passage.track));
        fit.is_right()
            || clips.all(|clip| {
                let instrument = self.first_segment(clip.sound_from);
                let owner = instrument.first().and_then(|slot| slot.owner);
                owner.is_some_and(|owner| !is_online(owner))
            })
    }
}

impl Passage {
    /// A span that plays as recorded has no bend and keeps its old hash.
    pub(super) fn slicing_algorithm(&self) -> Option<&'static [u8]> {
        let PassageSound::Audio(spans) = &self.sound else {
            return None;
        };
        spans
            .iter()
            .any(|span| matches!(&span.flex, Some((FlexMode::Slicing, _))))
            .then_some(SLICING_ALGORITHM)
    }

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
        let mut pieces = project.pieces(passage)?;
        // A print that stood in may still contain the previous file of these notes.
        if matches!(passage.sound, PassageSound::Notes { .. })
            && let Some(input) = self.job.input
        {
            let original = project.print(input)?.pieces.first()?;
            if pieces[0].file != original.file {
                pieces[0] = original.clone();
            }
        }
        Some(PrintBirth {
            effects: self.job.key.effects.clone(),
            recipe: self.job.key.recipe,
            file: self.file,
            gain: self.gain,
            bpm: self.bpm.get(),
            frames: self.frames,
            length: passage.end - passage.start,
            pieces,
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
        self.longest = self.longest.max(print.frames);
        if self.all.insert(id, (created, print)).is_some() {
            return;
        }
        let age = |id: &PrintId| (self.all.get(id).map(|(created, _)| *created), *id);
        if let Some(last) = last {
            let prints = self.by_effect.entry(last).or_default();
            prints.insert(prints.partition_point(|old| age(old) < age(&id)), id);
        }
        let prints = self.by_recipe.entry(recipe).or_default();
        prints.insert(prints.partition_point(|old| age(old) < age(&id)), id);
    }
}

/// A curve between two times, counted from the first. One that stays level is one
/// value, wherever its points are.
fn course(curve: &Curve, stretch: Stretch, logarithms: Logarithms) -> Vec<(Ticks, f64, Bend)> {
    let Stretch { start, end, .. } = stretch;
    // Only a curve that moves behind the end counts there, so that all other prints still fit. The
    // effects die away with the values from where the file stops following the song. So a jump
    // right there counts, but not a line that leaves there.
    let until = stretch.behind.map(|behind| behind.until);
    let moves = |until: &Ticks| {
        !curve.is_level(end as f64, *until as f64 - 0.5)
            || curve.at(end as f64) != curve.at(*until as f64)
    };
    let end = until.filter(moves).unwrap_or(end);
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
impl Project {
    /// The same print as a Moss up to 0.2.13 makes it.
    pub(crate) fn print_of_0_2_13(&self, job: &PrintJob) -> PrintJob {
        let (passage, segment) = (&job.passage, &job.segment);
        let same = PrintLogarithms::SameEverywhere;
        let effects = self.common_effects(
            passage,
            segment,
            Hashed::Old,
            Older::Newest,
            same,
            &mut EffectHashes::default(),
        );
        let effects = effects.unwrap();
        let key = PrintKey {
            recipe: self.recipe_with(passage, &effects, Hashed::Old).unwrap(),
            effects,
            is_marked: false,
        };
        PrintJob { key, ..job.clone() }
    }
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

    /// Up to 0.2.12, Moss took the logarithms of the system for a fader that moves.
    #[test]
    fn what_a_mac_has_printed_with_its_logarithms_is_exact_there() {
        for with in [
            PrintLogarithms::SameEverywhere,
            PrintLogarithms::OfTheSystem,
        ] {
            let (mut e, voice, segment) = song(TrackKind::Audio);
            let kick = e.add_track(TrackKind::Audio, "", None).unwrap();
            let drums = e.add_track(TrackKind::Bus, "", None).unwrap();
            e.set_output(&[kick], drums).unwrap();
            e.set_side_chain(&segment.through, Some(drums)).unwrap();
            for (track, file) in [(voice, 1), (kick, 2)] {
                let recording = NewRecording {
                    file: FileHash([file; 32]),
                    frames: 192_000,
                    beat_zero: 0,
                    bpm: Some(Bpm::default()),
                    follow_tempo: false,
                };
                e.add_recording(track, recording, 4 * Q, 0, "").unwrap();
            }
            // It begins in front of the region and ends with it.
            let line = [(0, -43.8), (12 * Q, -57.4)];
            e.add_points(Automated::Volume(kick), &line).unwrap();
            let p = e.project();
            let mut jobs = p.print_jobs(e.me(), |_| true, |_| true, |_, _| false);
            let mut job = jobs.remove(0);
            let mut hashes = EffectHashes::default();
            let origin = p.origin(&job.passage, &segment, &mut hashes);
            let key = p
                .print_key(
                    &job.passage,
                    &segment,
                    &origin,
                    Older::Newest,
                    with,
                    &mut hashes,
                )
                .ok();
            let mut hashes = EffectHashes::new(true);
            let same = PrintLogarithms::SameEverywhere;
            let shared = p
                .print_key(
                    &job.passage,
                    &segment,
                    &origin,
                    Older::Newest,
                    same,
                    &mut hashes,
                )
                .ok();
            assert_eq!(shared.as_ref(), Some(&job.key));
            let shared = p
                .print_key(
                    &job.passage,
                    &segment,
                    &origin,
                    Older::Newest,
                    with,
                    &mut hashes,
                )
                .ok();
            assert_eq!(shared, key);
            let is_same = key.as_ref() == Some(&job.key);
            job.key = key.unwrap();
            let bpm = p.bpm();
            let print = NewPrint {
                job,
                file: FileHash([9; 32]),
                gain: 1.,
                bpm,
                frames: 192_000,
            };
            e.publish_print(&print).unwrap();
            let p = e.project();
            let found = p.exact_print(&p.passages(voice)[0], &segment);
            assert_eq!(found.is_some(), is_same || cfg!(target_os = "macos"));
        }
    }

    /// A song with a side chain and many regions was too slow to edit.
    #[test]
    fn a_side_chain_looks_only_for_prints_that_can_still_sound() {
        let (mut e, kick, _) = song(TrackKind::Audio);
        for (number, file) in [3, 2, 2, 2, 2, 2].into_iter().enumerate() {
            let recording = NewRecording {
                file: FileHash([file; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: Some(Bpm::default()),
                follow_tempo: false,
            };
            let start = 8 * Q * number as Ticks;
            e.add_recording(kick, recording, start, 0, "").unwrap();
        }
        let p = e.project();
        let jobs = p.print_jobs(e.me(), |_| true, |_| true, |_, _| false);
        let publish = |e: &mut Editor, job: &PrintJob, frames| {
            e.publish_print(&NewPrint {
                job: job.clone(),
                file: FileHash([9; 32]),
                gain: 1.,
                bpm: Bpm::default(),
                frames,
            })
            .unwrap();
        };
        jobs.iter().for_each(|job| publish(&mut e, job, 98_400));
        let look = |e: &Editor| {
            let p = e.project();
            let looked_for = std::cell::Cell::new(0);
            let print_of = |passage: &Passage, segment: &Segment| {
                looked_for.set(looked_for.get() + 1);
                p.exact_print(passage, segment)
            };
            let last = p.passages(kick).pop().unwrap();
            let found = p.detector_passages_with(kick, last.start, last.end, &print_of);
            let found = found.unwrap().into_iter().map(|(p, _)| p.start / (8 * Q));
            (looked_for.get(), found.collect::<Vec<_>>())
        };
        assert_eq!(look(&e), (1, vec![5]));
        // An echo of the first one goes on into the last.
        publish(&mut e, &jobs[0], 48_000 * 60);
        assert_eq!(look(&e).1, [0, 5]);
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
        for (track, file) in [(key, 4), (voice, 5)] {
            let p = e.project();
            // Otherwise the voice waits for a new file of the keys.
            let can_run = |device: &Device| track == key || device.name() != "Reverb";
            let jobs = p.print_jobs(e.me(), can_run, |_| true, |_, _| false);
            let mut jobs = jobs.into_iter().filter(|job| job.passage.track == track);
            let job = p.print_of_0_2_13(&jobs.next().unwrap());
            let bpm = job.tempo.first();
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
        // What is made now hears the old file, too, as long as there is no other.
        let heard = p.detector_passages(key, passage.start, passage.end);
        let file = |found: &(Passage, Option<Printed>)| found.1.as_ref().unwrap().file;
        assert_eq!(
            heard.unwrap().iter().map(file).collect::<Vec<_>>(),
            [FileHash([4; 32])]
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
            let stretch = Stretch::to_the_end(0, 100, Hashed::Now);
            let course = course(&curve, stretch, Logarithms::SAME_EVERYWHERE);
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
        let now = job(&e);
        assert!(matches!(now.passage.sound, PassageSound::Live { .. }));
        let old = e.project().print_of_0_2_13(&now);
        assert_eq!(old.key.recipe, now.key.recipe);
        assert_ne!(old.key.effects, now.key.effects);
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
        let now = job(&e);
        let mut old = e.project().print_of_0_2_13(&now);
        assert_ne!(old.key.recipe, now.key.recipe);
        assert_ne!(old.key.effects, now.key.effects);
        let same_length = old.key.recipe;
        // One for a longer region comes first, then one for this.
        for recipe in [[7; 32], same_length] {
            old.key.recipe = recipe;
            publish(&mut e, old.clone());
            let p = e.project();
            let (passage, segment) = (&p.passages(bass)[0], &p.segments(bass)[0]);
            assert!(p.exact_print(passage, segment).is_none());
            let common = p.common_print(passage, segment, &mut EffectHashes::default(), |_| true);
            assert_eq!(common.is_some(), recipe == same_length);
            let older = p.older_print(passage, segment, |slot| slot == eq, |_| true);
            assert!(older.is_some());
        }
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
            let now = job(&e);
            assert!(matches!(now.passage.sound, PassageSound::Live { .. }));
            let old = e.project().print_of_0_2_13(&now);
            assert_eq!(old.key.recipe, now.key.recipe, "{name}");
            assert_eq!(old.key.effects != now.key.effects, is_new, "{name}");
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
            let old = e.project().print_of_0_2_13(&job(&e));
            publish(&mut e, old);
            let p = e.project();
            assert_eq!(p.algorithm(p.slot(first).unwrap()), None);
            let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
            assert!(p.print_until(passage, segment, None).begins > end);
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
        let now = job(&e);
        assert!(e.project().goes_with_the_song(&now.passage));
        let old = e.project().print_of_0_2_13(&now);
        // That version would play the new file in each place, so it must not find it.
        assert_ne!(old.key.recipe, now.key.recipe);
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
        let kick_old = e.project().print_of_0_2_13(&kick_now);
        let mut pad_old = current(pad);
        let gate = pad_old.segment.through[0];
        e.set_side_chain(&[gate], Some(kick)).unwrap();
        publish(&mut e, kick_old);
        pad_old = e.project().print_of_0_2_13(&pad_old);
        publish(&mut e, pad_old.clone());

        let p = e.project();
        let (passage, segment) = (&pad_old.passage, &pad_old.segment);
        let mut hashes = EffectHashes::new(true);
        let origin = p.origin(passage, segment, &mut hashes);
        let with = PrintLogarithms::SameEverywhere;
        let key = p.print_key(passage, segment, &origin, Older::None, with, &mut hashes);
        assert!(key.is_err());
        let key = p.print_key(passage, segment, &origin, Older::Newest, with, &mut hashes);
        assert!(key.is_ok());
        let older = p
            .older_print(passage, segment, |slot| slot == gate, |_| true)
            .unwrap();
        assert_eq!(older[0].file, FileHash([9; 32]));
        assert!(p.exact_print(passage, segment).is_none());
        // The Gate has to wait for the new file of the kick, because that is made here.
        let waiting = jobs(&e);
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0], kick_now);
        // If somebody else makes it, nobody knows whether they will, so the old one goes in.
        let not_the_limiter = |device: &Device| device.name() != "Limiter";
        let p = e.project();
        let others = p.print_jobs(e.me(), not_the_limiter, |_| true, |_, _| false);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].passage.track, pad);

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
        assert_ne!(jobs[0].key.effects, pad_old.key.effects);
    }
}
