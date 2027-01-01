//! The project as people see it, computed from the [`Document`](crate::Document)
//! in `build_project.rs`.

pub(super) mod arrangement;
pub(super) mod audio_files;
pub(super) mod automation_curve;
pub(super) mod build_project;
pub(super) mod flex;
pub(super) mod id;
pub(super) mod logarithms;
pub(super) mod mixing;
pub(super) mod sampler_zones;
pub(super) mod stacks;
pub(super) mod takes;
pub(super) mod value;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::playback::Halves;
use crate::playback::track_renders::Prints;
use crate::project::flex::FlexMarker;
use crate::project::mixing::{MainOutput, Points};
use crate::project::takes::Members;
use crate::{
    Automated, Bars, Bend, Bpm, BusSend, ChangeId, Chosen, ClipId, CompId, ControlId, ControlKind,
    Device, FileHash, FlexMap, FlexMode, Loop, MAX_TIME, NoteId, ObjectId, PersonId, Placement,
    PointId, SendId, SlotId, SourceId, TakeFolder, TakeFolderId, Ticks, TimeSignature, TrackId,
    TrackKind, VersionId,
};

/// The loudest setting of a track, as in Logic Pro.
pub const MAX_VOLUME_DB: f64 = 6.0;
/// Silence. Faders end here.
pub const MIN_VOLUME_DB: f64 = -96.0;
/// The gain of a clip goes this far in both directions.
pub const MAX_CLIP_GAIN_DB: f64 = 30.0;
/// No fade is longer.
pub const MAX_FADE_MS: f64 = 600_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    /// 0xRRGGBB. `None` lets the app choose.
    pub colour: Option<u32>,
    /// Sort key. Gaps between keys let a track be inserted without renumbering
    /// its neighbours; equal keys fall back to the id, so order is total.
    pub order: i64,
    /// How many tracks were created before it, with the deleted ones. A track
    /// without a colour gets one by this number, and keeps it wherever it goes.
    pub created: usize,
    /// [`MIN_VOLUME_DB`] is silence.
    pub volume_db: f64,
    /// -1 is left, 1 is right.
    pub pan: f64,
    pub muted: bool,
    /// Whether flex markers are heard, and how. Only of audio tracks.
    pub flex: Option<FlexMode>,
    /// How they were heard before that was switched off.
    pub flex_before: Option<FlexMode>,
    /// The bus that it goes into, or [`TrackId::OUTPUT`]. `None` for No Output and Stereo Out.
    pub output: Option<TrackId>,
    /// Instrument and zero-based stereo output. Pair zero stays on the strip.
    pub input: Option<(TrackId, u8)>,
    pub(crate) wanted_input: Option<(ChangeId, TrackId, SlotId, u8)>,
    pub(crate) no_output: bool,
    /// Whether it has a row in the tracks area. Tracks with clips always do.
    pub is_shown: bool,
    /// Immediate enclosing folder or summing bus, after resolving concurrent moves.
    pub stack: Option<TrackId>,
    /// Its faders and knobs stay where they are, whatever its curves say.
    pub ignores_automation: bool,
    /// What somebody has chosen, and when. It may not be there any more.
    pub(crate) wanted_output: Option<(ChangeId, TrackId)>,
}

/// When each track was created and where it stands, also if it is deleted.
#[derive(Clone, Debug, Default)]
pub(crate) struct Births(pub BTreeMap<TrackId, (ChangeId, i64)>);

/// Two projects are the same whatever was in them before. What follows from it is
/// in [`Track::created`].
impl PartialEq for Births {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Where the plug-ins were that have been removed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Removed(pub BTreeMap<SlotId, TrackId>);

/// As for [`Births`]: a plug-in that came and went by undo leaves the same project.
impl PartialEq for Removed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// A plug-in on a track.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub id: SlotId,
    pub track: TrackId,
    pub device: Device,
    pub bypassed: bool,
    pub side_chain: Option<TrackId>,
    pub output_names: Vec<String>,
    pub plugin_build: Option<[u8; 16]>,
    pub(crate) wanted_side_chain: Option<(ChangeId, TrackId)>,
    /// The file with its settings. `None`: as the plug-in starts.
    pub state: Option<FileHash>,
    /// Only this person may change the settings, and the notes that an
    /// instrument plays. `None`: everybody.
    pub owner: Option<PersonId>,
    /// Where the knobs of a built-in effect are. Those that nobody has turned are
    /// not in it.
    pub knobs: BTreeMap<u16, f64>,
    /// Of a Wave Synth. Empty: Macro 1 to 4.
    pub macro_names: [String; 4],
    /// The sound that a Wave Synth got last, also after somebody has turned its knobs. Can be
    /// empty, or a name that only somebody else has.
    pub preset: String,
    pub(crate) position: i64,
    /// Of two instruments on one track, the one that was added last plays.
    pub(crate) created: ChangeId,
}

/// The notes or the recording that clips show a part of.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: SourceId,
    pub kind: SourceKind,
    /// Where it begins. Zero, or less for a recording that has something before
    /// its beat zero.
    pub start: Ticks,
    pub end: Ticks,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceKind {
    /// [`Project::notes`] and [`Project::controls`] have what is in it.
    Midi {
        copied_from: Option<SourceId>,
        signature: TimeSignature,
    },
    Recording(Recording),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub file: FileHash,
    /// Length of the file. All frames are counted at
    /// [`SAMPLE_RATE`](crate::SAMPLE_RATE), whatever the rate of the file is.
    pub frames: u64,
    /// The frame that lies on beat zero of the source.
    pub beat_zero: i64,
    /// The tempo that it was recorded at.
    pub bpm: Bpm,
    pub tempo: crate::TempoMap,
    pub author: PersonId,
}

/// Parts of the same key or controller are one sound where they touch if
/// `to` and `from` name the same edge. Recording takes and applying MIDI
/// effects can make these IDs. Copies keep them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hold {
    pub from: Option<ObjectId>,
    pub to: Option<ObjectId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: NoteId,
    pub hold: Hold,
    /// In time of the source.
    pub start: Ticks,
    pub length: Ticks,
    /// MIDI key number, 0..=127.
    pub key: u8,
    /// MIDI velocity, 1..=127. At 0 it makes no sound of its own and only lengthens the one
    /// that it goes on from: a key was let go a little behind the edge.
    pub velocity: u8,
}

impl Note {
    pub fn end(&self) -> Ticks {
        self.start + self.length
    }
}

/// A controller event: the sustain pedal, pitch bend and so on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub id: ControlId,
    pub hold: Hold,
    /// In time of the source.
    pub tick: Ticks,
    pub kind: ControlKind,
    /// See [`ControlKind`] for its range.
    pub amount: f32,
    /// Of the line to the next event of this kind. Only plug-in parameters have lines.
    pub bend: Bend,
}

/// What a source contains, sorted by time.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Events {
    pub notes: Arc<Vec<Note>>,
    pub controls: Arc<Vec<Control>>,
    /// Of a recording, sorted by frame and id. [`Project::flex`] has those that
    /// make sense together.
    pub flex: Vec<FlexMarker>,
    pub pitches: BTreeMap<u64, crate::PitchNote>,
}

/// The drag mode belongs to this window. Only the resulting edits travel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DragMode {
    #[default]
    Overlap,
    NoOverlap,
    XFade,
}

/// The numbers are part of the document format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FadeType {
    #[default]
    Out = 0,
    X = 1,
    EqP = 2,
    XS = 3,
}

impl FadeType {
    /// Bend time with a rational curve. Its slope is finite at both ends.
    /// Both sides use the same clock, even when the curve is asymmetric.
    pub fn gain(self, x: f32, curve: i8, incoming: bool) -> f32 {
        let x = x.clamp(0., 1.);
        let bend = f32::from(curve.clamp(-99, 99)) / 110.;
        let x = if curve == 0 {
            x
        } else {
            x * (1. + bend) / (1. + bend * (2. * x - 1.))
        };
        let x = if self == Self::XS {
            x * x * (3. - 2. * x)
        } else {
            x
        };
        let y = if incoming { x } else { 1. - x }.clamp(0., 1.);
        if self == Self::EqP { y.sqrt() } else { y }
    }
}

/// A region, as Logic Pro calls it: a window on a source, put on a track.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    /// On the timeline.
    pub start: Ticks,
    /// On the timeline, without the repeats of a loop.
    pub length: Ticks,
    /// Whether it holds notes or audio.
    pub kind: TrackKind,
    /// Of a take folder: that of the take that it plays, or of the first one in
    /// its comp. [`Project::sections`] has them all.
    pub source: SourceId,
    /// Set if it is a take folder. The time of the source is that of the folder
    /// then.
    pub chosen: Option<Chosen>,
    /// The part of the source that it shows, in time of the source.
    pub source_start: Ticks,
    pub source_end: Ticks,
    /// Nobody has trimmed its right edge, so it grows with the source.
    pub is_open_ended: bool,
    /// The track whose instrument plays the notes.
    pub sound_from: TrackId,
    /// Set where an instrument inside a stack plays it: the main track on which it lies.
    pub above: Option<TrackId>,
    pub looped: Loop,
    /// Where the last repeat ends; the end of the clip if it does not loop.
    pub repeats_until: Ticks,
    pub name: String,
    pub colour: Option<u32>,
    pub muted: bool,
    pub gain_db: f64,
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    pub fade_in_curve: i8,
    pub fade_out_curve: i8,
    pub fade_type: FadeType,
    /// Audio region controls, in semitones and cents respectively.
    pub transpose: i8,
    pub fine_tune: i8,
    /// Stored even while Flex is on.
    pub reverse: bool,
    pub reversed: bool,
    /// Duration as a multiple of the original.
    pub stretch: f64,
    /// Whether audio is stretched when the tempo changes.
    pub follow_tempo: bool,
    /// The version that it stays with. `None`: the newest.
    pub pinned: Option<VersionId>,
    pub(crate) layer: i64,
    pub(crate) layer_offset: Ticks,
    pub(crate) fixed_pass: bool,
    pub(crate) fade_in_before_ms: f64,
    pub(crate) fade_out_after_ms: f64,
    pub(crate) comp_seam: bool,
    pub(crate) cross_length: f64,
    pub(crate) time: crate::time::tempo::ClipTime,
}

impl Clip {
    /// Of audio regions that overlap, the highest is the one that is heard: the one
    /// that starts last, as in Logic Pro. The sound, the window and the checks all ask
    /// here. Programs that share a song have to agree, so this must never change.
    pub fn height(&self) -> impl Ord + use<> {
        (self.begins_at(), self.layer, self.source_start, self.id)
    }

    /// Where it starts as far as others on its track are concerned. Of a loop that was
    /// cut, the repeats behind the cut are another region, which still begins there.
    pub(crate) fn begins_at(&self) -> Ticks {
        self.start - self.layer_offset
    }

    pub fn end(&self) -> Ticks {
        self.start + self.length
    }

    /// The region end including any loop with a fixed stop.
    pub fn end_with_fixed_loop(&self) -> Ticks {
        match self.looped {
            Loop::Until(tick) => tick.min(MAX_TIME).max(self.end()),
            Loop::Off | Loop::UntilNext => self.end(),
        }
    }

    /// Whether the ends meet and the outgoing fade can form a crossfade here.
    pub fn can_crossfade_into(&self, next: &Self) -> bool {
        !(self.muted
            || next.muted
            || self.track != next.track
            || self.repeats_until != next.start
            || self.fade_type == FadeType::Out
            || self.fade_out_after_ms != 0.
            || self.fade_out_ms <= 0.
            || (next.start - self.start) % self.length != 0
            || self.comp_seam)
    }

    /// Whether it loops and has room for that. The last repeat can be cut off.
    pub fn repeats(&self) -> bool {
        self.repeats_until > self.end()
    }

    /// Whether nobody has edited it. A new tempo alone changes the length of what
    /// does not follow it.
    pub fn is_same_but_for_tempo(&self, other: &Self) -> bool {
        let mut this = self.clone();
        (this.length, this.time) = (other.length, other.time.clone());
        this == *other
    }

    /// Both halves must have length on the timeline and in the source.
    pub fn can_split_at(&self, at: Ticks) -> bool {
        let cut = self.to_source(at);
        self.start < at && at < self.end() && self.source_start < cut && cut < self.source_end
    }

    /// The time in the source that is heard at `tick` of the timeline, in the
    /// first pass of a loop.
    pub fn to_source(&self, tick: Ticks) -> Ticks {
        self.source_between(tick, self.source_start, self.source_end)
    }

    /// Several source ticks can share a song tick. At a displayed boundary retain
    /// the original cut, including when the pass has a saved fractional edge.
    pub fn source_between(&self, tick: Ticks, first: Ticks, last: Ticks) -> Ticks {
        for edge in [first, last] {
            if self.to_timeline(edge) == tick {
                return edge;
            }
        }
        if self.reversed {
            return self.source_at(self.start, tick as f64).round() as Ticks;
        }
        match self.time.ratio() {
            Some(ratio) => {
                self.source_start + ((tick - self.start) as f64 / ratio).round() as Ticks
            }
            None => self.source_at(self.start, tick as f64).round() as Ticks,
        }
    }

    pub(crate) fn source_at(&self, pass: Ticks, tick: f64) -> f64 {
        if self.reversed {
            let frames = self.time.song.frames_at(tick) - self.time.song.frames_at(pass as f64);
            let end = self.time.source.frames_at(self.source_end as f64)
                + self.time.fraction(self.source_end);
            self.time.source.tick_at(end - frames / self.stretch)
        } else {
            self.time.source(pass, self.source_start, tick)
        }
    }

    pub(crate) fn when(&self, pass: Ticks, tick: f64) -> f64 {
        if self.reversed {
            let frames = self.time.source.frames_at(self.source_end as f64)
                + self.time.fraction(self.source_end)
                - self.time.source.frames_at(tick);
            self.time
                .song
                .tick_at(self.time.song.frames_at(pass as f64) + frames * self.stretch)
        } else {
            self.time.timeline(pass, self.source_start, tick)
        }
    }

    /// The opposite of [`Self::to_source`].
    pub fn to_timeline(&self, source_tick: Ticks) -> Ticks {
        if source_tick == self.source_start {
            return if self.reversed {
                self.end()
            } else {
                self.start
            };
        }
        if source_tick == self.source_end {
            return if self.reversed {
                self.start
            } else {
                self.end()
            };
        }
        if self.reversed {
            return self.edge_at(source_tick);
        }
        match self.time.ratio() {
            Some(ratio) => {
                self.start + ((source_tick - self.source_start) as f64 * ratio).round() as Ticks
            }
            None => self.edge_at(source_tick),
        }
    }

    /// Where a cut at this time of the source would lie on the timeline. What is on
    /// both sides of it ends and begins there.
    pub fn edge_at(&self, source_tick: Ticks) -> Ticks {
        if self.reversed {
            self.time.edge(self.start, source_tick, self.source_end)
        } else {
            self.time.edge(self.start, self.source_start, source_tick)
        }
    }

    const MIN_STRETCH: f64 = 0.25;
    const MAX_STRETCH: f64 = 4.;

    pub(crate) fn limit_stretch(factor: f64) -> f64 {
        factor.clamp(Self::MIN_STRETCH, Self::MAX_STRETCH)
    }

    /// Keep a group drag within this recording's remaining stretch range.
    pub fn limit_stretch_ratio(&self, ratio: f64) -> f64 {
        if self.kind == TrackKind::Audio {
            ratio.clamp(
                Self::MIN_STRETCH / self.stretch,
                Self::MAX_STRETCH / self.stretch,
            )
        } else {
            ratio
        }
    }

    /// A non-following recording stretches in seconds, even where the
    /// pointer crosses a tempo change. Notes and following audio use beats.
    pub fn stretch_ratio_to(&self, end: Ticks) -> f64 {
        self.time.song.frames_between(self.start, end)
            / self.time.song.frames_between(self.start, self.end())
    }

    /// Length at a proposed position and duration, using the same rounding
    /// as the stored source window, in either playback direction.
    pub fn length_at(&self, start: Ticks, ratio: f64) -> Ticks {
        if self.kind != TrackKind::Audio {
            return ((self.length as f64 * ratio).round() as Ticks).max(1);
        }
        let mut time = self.time.clone();
        time.scale = Some(Self::limit_stretch(self.stretch * ratio));
        (time.edge(start, self.source_start, self.source_end) - start).max(1)
    }

    /// The clipboard keeps the source window but the destination supplies its tempo.
    pub fn length_at_tempo(&self, start: Ticks, tempo: &crate::TempoMap, keep_pass: bool) -> Ticks {
        if self.kind != TrackKind::Audio || self.follow_tempo || (keep_pass && self.fixed_pass) {
            return self.length;
        }
        let mut time = self.time.clone();
        time.song = tempo.clone();
        (time.edge(start, self.source_start, self.source_end) - start).clamp(1, MAX_TIME)
    }

    /// Where it is, said with its left edge.
    pub(crate) fn placement(&self) -> Placement {
        self.placement_for(self.reversed)
    }

    pub(crate) fn placement_for(&self, reversed: bool) -> Placement {
        Placement {
            track: self.track,
            sound_from: self.sound_from,
            source_tick: if reversed {
                self.source_end
            } else {
                self.source_start
            },
            at: self.start,
            layer: self.layer,
        }
    }
}

/// The sound that somebody's computer made of a source.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub id: VersionId,
    pub source: SourceId,
    /// The plug-ins that made it.
    pub slots: Vec<SlotId>,
    pub recipe: RenderFingerprint,
    pub file: FileHash,
    pub outputs: BTreeMap<u8, FileHash>,
    /// Multiply the samples by this: files are turned down before they clip.
    pub gain: f64,
    /// The tempo that it was rendered at.
    pub bpm: Bpm,
    pub tempo: crate::TempoMap,
    /// The frame that lies on beat zero of the source.
    pub beat_zero: i64,
    pub frames: u64,
    /// Of the source. What the file has after that is the tail.
    pub length: Ticks,
    pub name: String,
}

impl Version {
    pub fn files(&self) -> impl Iterator<Item = FileHash> + '_ {
        std::iter::once(self.file).chain(self.outputs.values().copied())
    }
}

/// Everything that decides how a source sounds, as a hash. Sources with equal
/// recipes can use the same file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RenderFingerprint {
    pub full: [u8; 32],
    /// The same without the tempo. A version that differs only in tempo can be
    /// stretched until the right one is there.
    pub without_tempo: [u8; 32],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: PersonId,
    pub name: String,
    /// 0xRRGGBB
    pub colour: Option<u32>,
}

/// Versions, found by what they were made from. Of several, the newest one.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Versions {
    all: BTreeMap<VersionId, (ChangeId, Version)>,
    pub by_recipe: BTreeMap<[u8; 32], VersionId>,
    pub by_music: BTreeMap<[u8; 32], VersionId>,
    /// All of them, newest last.
    pub by_source: BTreeMap<SourceId, Vec<VersionId>>,
}

/// A place where the tempo of the song changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoPoint {
    /// `None` at the start of the song, where there always is a tempo.
    pub id: Option<PointId>,
    pub tick: Ticks,
    pub bpm: Bpm,
    /// `None` holds the tempo until the next point. Zero is a straight ramp.
    pub bend: Option<f64>,
}

/// The tracks, clips and everything else that a document describes.
///
/// It can only be read. [`Editor`](crate::Editor) changes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub(crate) name: String,
    pub(crate) bpm: Bpm,
    pub(crate) tempo: crate::TempoMap,
    pub(crate) bends: BTreeMap<PointId, f64>,
    pub(crate) start_bend: Option<f64>,
    pub(crate) bars: Bars,
    pub(crate) keys: crate::Keys,
    pub(crate) chords: Vec<crate::ChordSpan>,
    pub(crate) hidden_chords: BTreeMap<Ticks, Vec<crate::ChordId>>,
    pub(crate) markers: Vec<crate::Marker>,
    pub(crate) song_sections: Vec<crate::SongSection>,
    /// Without the main output.
    pub(crate) tracks: BTreeMap<TrackId, Track>,
    pub(crate) children: BTreeMap<Option<TrackId>, Vec<TrackId>>,
    pub(crate) births: Births,
    pub(crate) main_output: MainOutput,
    pub(crate) groups: crate::project::mixing::Groups,
    /// All that are not deleted, also those that lead nowhere.
    pub(crate) sends: BTreeMap<SendId, BusSend>,
    /// The sends that are heard, by the track that they come from.
    pub(crate) routes: BTreeMap<TrackId, Vec<BusSend>>,
    /// Curves with at least one point, also of what is deleted.
    pub(crate) points: BTreeMap<Automated, Points>,
    /// First-pass events and the complete played curves, by instrument track.
    pub(crate) region_points: BTreeMap<TrackId, BTreeMap<Automated, Points>>,
    /// MIDI controllers that keep their value across region boundaries.
    pub(crate) controllers: BTreeMap<TrackId, BTreeMap<ControlKind, crate::Curve>>,
    /// All that are not deleted, also those that do not play.
    pub(crate) zones: BTreeMap<crate::ZoneId, (SlotId, crate::Sound)>,
    pub(crate) slots: BTreeMap<SlotId, Slot>,
    /// The slots that play, in order. Also of deleted tracks, because clips may
    /// still use their instrument.
    pub(crate) midi_strips: BTreeMap<TrackId, Vec<Slot>>,
    pub(crate) strips: BTreeMap<TrackId, Vec<Slot>>,
    pub(crate) sources: BTreeMap<SourceId, Source>,
    /// Also of sources that have not arrived yet.
    pub(crate) events: BTreeMap<SourceId, Events>,
    /// Only of recordings that have markers.
    pub(crate) flexes: BTreeMap<SourceId, FlexMap>,
    /// Those with at least one take.
    pub(crate) take_folders: BTreeMap<TakeFolderId, TakeFolder>,
    /// The same for regions that play a take of notes which has been deleted: with that one.
    pub(crate) with_deleted: BTreeMap<ClipId, TakeFolder>,
    /// Also of folders that have not arrived yet, and what is deleted.
    pub(crate) members: BTreeMap<TakeFolderId, Members>,
    /// What has been chosen for each comp, one thing over the other.
    pub(crate) comp_parts: BTreeMap<CompId, BTreeSet<ObjectId>>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
    /// By instrument track: the regions from main tracks as this track plays them, in id order.
    pub(crate) layers: BTreeMap<TrackId, Vec<Clip>>,
    pub(crate) removed: Removed,
    /// The clips by track and time, made again for each track on which one has changed. Tracks
    /// without clips are not in it.
    placed: BTreeMap<TrackId, Vec<Placed>>,
    /// Regions that can play on into each other, by region track, instrument track and source.
    pub(super) joined: BTreeMap<(TrackId, TrackId, SourceId), Halves>,
    /// Older MIDI loops still following their source, with the end each shows.
    pub(crate) open_loops: Vec<(ClipId, Ticks)>,
    /// Clips whose track is deleted, or whose track or source has not arrived.
    pub(crate) hidden: BTreeSet<ClipId>,
    pub(crate) versions: Versions,
    pub(crate) prints: Prints,
    pub(crate) people: BTreeMap<PersonId, Person>,
    pub(crate) end: Ticks,
}

/// Where a region is, in the list of its track. See [`Project::placed_on`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub id: ClipId,
    pub start: Ticks,
    /// With its loops.
    pub end: Ticks,
    /// The latest end of this one and all before it.
    pub through: Ticks,
}

impl Placed {
    /// In the order of their starts, and as they come where they start together.
    pub fn in_time<'a>(clips: impl IntoIterator<Item = &'a Clip>) -> Vec<Self> {
        let mut lane: Vec<_> = clips
            .into_iter()
            .map(|clip| Self {
                id: clip.id,
                start: clip.start,
                end: clip.repeats_until,
                through: 0,
            })
            .collect();
        lane.sort_by_key(|placed| placed.start);
        let mut through = 0;
        for placed in &mut lane {
            through = through.max(placed.end);
            placed.through = through;
        }
        lane
    }

    /// The regions in the list that overlap this range.
    pub fn between(lane: &[Self], from: Ticks, to: Ticks) -> impl Iterator<Item = &Self> {
        let first = lane.partition_point(|placed| placed.through <= from);
        let last = lane.partition_point(|placed| placed.start < to);
        let placed = lane[first.min(last)..last].iter();
        #[cfg(any(test, feature = "clip-visits"))]
        let placed = placed.inspect(|_| CLIP_VISITS.set(CLIP_VISITS.get() + 1));
        placed.filter(move |placed| placed.end > from)
    }
}

/// What edits may have changed, for whoever keeps something computed from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dirty {
    /// Tracks whose clips, notes, plug-ins or mixer settings are different, and
    /// those that came or went.
    pub tracks: BTreeSet<TrackId>,
    /// The tempo or the time signatures.
    pub time: bool,
    /// People, versions, global lanes without sound, the name of the project.
    pub other: bool,
}

impl Dirty {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.tracks.extend(other.tracks);
        self.time |= other.time;
        self.other |= other.other;
    }
}

#[cfg(any(test, feature = "clip-visits"))]
thread_local! {
    /// How many regions have been looked at.
    pub static CLIP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How often the placement and loop indexes have been refreshed.
    pub static LOOP_REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    pub(crate) static PASS_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Project {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn tempo(&self) -> &crate::TempoMap {
        &self.tempo
    }

    /// How a tempo point leads to the next one, see
    /// [`Editor::bend_points`](crate::Editor::bend_points).
    pub fn bend(&self, id: PointId) -> Option<f64> {
        self.bends.get(&id).copied()
    }

    /// Everything that the tempo is made of, from the start of the song.
    pub fn tempo_points(&self) -> impl Iterator<Item = TempoPoint> + '_ {
        let start = TempoPoint {
            id: None,
            tick: 0,
            bpm: self.bpm,
            bend: self.start_bend,
        };
        let points = self.points.get(&Automated::Tempo);
        let points = points.into_iter().flat_map(|points| points.list.iter());
        // One at zero has no effect.
        let later = points.filter(|point| point.tick > 0);
        std::iter::once(start).chain(later.map(|point| TempoPoint {
            id: Some(point.id),
            tick: point.tick,
            bpm: Bpm::new(point.value).unwrap_or_default(),
            bend: self.bend(point.id),
        }))
    }

    /// `None` means the tempo at the start of the song, which is always there.
    pub fn tempo_point(&self, id: Option<PointId>) -> Option<TempoPoint> {
        self.tempo_points().find(|it| it.id == id)
    }

    /// The last one at or before `tick`.
    pub fn tempo_point_at(&self, tick: Ticks) -> TempoPoint {
        let before = self.tempo_points().take_while(|it| it.tick <= tick.max(0));
        before.last().expect("there is a tempo at zero")
    }

    /// Each ramp, as the point where it begins and the one where it ends.
    fn tempo_ramps(&self) -> impl Iterator<Item = (TempoPoint, TempoPoint)> + '_ {
        let pairs = self.tempo_points().zip(self.tempo_points().skip(1));
        pairs.filter(|(from, _)| from.bend.is_some())
    }

    /// The bends of the point before `tick` and of a new one at `tick`, with which a
    /// ramp keeps its course through the new one.
    pub fn ramp_split_at(&self, tick: Ticks) -> [Option<f64>; 2] {
        let mut ramps = self.tempo_ramps();
        let ramp = ramps.find(|(from, to)| from.tick < tick && tick < to.tick);
        let Some((from, to)) = ramp else {
            return [None, None];
        };
        // The ramp is x + bend * x * (1 - x). So are its two parts, when each is
        // stretched to its own ends.
        let bend = from.bend.unwrap_or_default().clamp(-1.0, 1.0);
        let x = (tick - from.tick) as f64 / (to.tick - from.tick) as f64;
        let first = bend * x / (1.0 + bend * (1.0 - x));
        let second = bend * (1.0 - x) / (1.0 - bend * x);
        [Some(first), Some(second)]
    }

    pub(crate) fn has_tempo_ramp(&self, range: &std::ops::Range<Ticks>) -> bool {
        self.tempo_ramps()
            .any(|(from, to)| from.tick < range.end && to.tick >= range.start)
    }

    /// Without these points a ramp would be gone or lead to somewhere else.
    pub(crate) fn ends_of_tempo_ramps(&self) -> Vec<PointId> {
        let ends = self.tempo_ramps().flat_map(|(from, to)| [from.id, to.id]);
        ends.flatten().collect()
    }

    pub fn bpm(&self) -> Bpm {
        self.bpm
    }

    /// The time signatures, and where they put the bar lines.
    pub fn bars(&self) -> &Bars {
        &self.bars
    }

    /// Also buses and the main output.
    pub fn track(&self, id: TrackId) -> Option<&Track> {
        match id {
            TrackId::OUTPUT => Some(&self.main_output.0),
            id => self.tracks.get(&id),
        }
    }

    /// The rows of the tracks area. [`Project::strips_in_order`] has everything
    /// that is in the mixer.
    pub fn tracks_in_order(&self) -> Vec<&Track> {
        let mut tracks = self.track_order();
        tracks.retain(|t| t.is_shown);
        tracks
    }

    /// How many rows the tracks area has.
    pub fn track_count(&self) -> usize {
        let all = self.tracks.values().chain([&self.main_output.0]);
        all.filter(|track| track.is_shown).count()
    }

    /// The plug-ins of a track in the order of the signal: the instrument if
    /// there is one, then the effects. Bypassed ones are included. Also answers
    /// for a deleted track, whose instrument clips may still use.
    pub fn slots(&self, track: TrackId) -> &[Slot] {
        self.strips.get(&track).map_or(&[], Vec::as_slice)
    }

    /// Those of all strips, and those of deleted tracks whose instrument a region still uses.
    pub fn slots_in_use(&self) -> impl Iterator<Item = &Slot> {
        let strips = self.strips_in_order().into_iter().map(|track| track.id);
        let played: BTreeSet<_> = self.clips().map(|clip| clip.sound_from).collect();
        let gone = played.into_iter().filter(|id| self.track(*id).is_none());
        strips.chain(gone).flat_map(|track| self.slots(track))
    }

    pub fn slot(&self, id: SlotId) -> Option<&Slot> {
        self.slots.get(&id)
    }

    /// The nth instance of this plug-in, including bypassed slots.
    pub fn parameter_slot(
        &self,
        track: TrackId,
        plugin: crate::PluginKey,
        nth: u8,
    ) -> Option<SlotId> {
        self.instances(track, plugin).nth(usize::from(nth))
    }

    pub fn parameter_device(&self, slot: SlotId) -> Option<(crate::PluginKey, u8)> {
        let found = self.slot(slot)?;
        let key = found.device.plugin_key()?;
        let nth = self.instances(found.track, key).position(|id| id == slot)?;
        Some((key, nth.try_into().ok()?))
    }

    pub fn parameter_kind(&self, slot: SlotId, parameter: u32) -> Option<ControlKind> {
        let (plugin, nth) = self.parameter_device(slot)?;
        Some(ControlKind::Parameter {
            plugin,
            nth,
            parameter,
        })
    }

    pub fn resolve_parameter(&self, track: TrackId, kind: ControlKind) -> Option<(SlotId, u32)> {
        let ControlKind::Parameter {
            plugin,
            nth,
            parameter,
        } = kind
        else {
            return None;
        };
        Some((self.parameter_slot(track, plugin, nth)?, parameter))
    }

    fn instances(&self, track: TrackId, plugin: crate::PluginKey) -> impl Iterator<Item = SlotId> {
        self.slots(track)
            .iter()
            .filter(move |slot| slot.device.plugin_key() == Some(plugin))
            .map(|slot| slot.id)
    }

    pub fn instrument(&self, track: TrackId) -> Option<&Slot> {
        let first = self.slots(track).first();
        first.filter(|slot| slot.device.is_instrument())
    }

    /// Whether the notes of this track sound through a plug-in that belongs to one
    /// person, who makes files of them for the others.
    pub(crate) fn has_rendered_instrument(&self, track: TrackId) -> bool {
        self.instrument(track)
            .is_some_and(|slot| slot.device.plugin().is_some())
    }

    pub fn clip(&self, id: ClipId) -> Option<&Clip> {
        self.clips.get(&id)
    }

    /// A copy for playback while region gains are being dragged, before the edit.
    pub fn with_clip_gains(&self, gains: &BTreeMap<ClipId, f64>) -> Project {
        let mut project = self.clone();
        for (&id, &gain) in gains {
            if let Some(clip) = project.clips.get_mut(&id) {
                clip.gain_db = gain.clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB);
            }
        }
        for clip in project.layers.values_mut().flatten() {
            if let Some(&gain) = gains.get(&clip.id) {
                clip.gain_db = gain.clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB);
            }
        }
        project
    }

    /// For playback with the settings of a tried preset.
    pub fn with_slot(mut self, slot: &Slot) -> Project {
        if let Some(current) = self.slots.get_mut(&slot.id)
            && current.device == slot.device
        {
            let replace = |current: &mut Slot| {
                current.knobs.clone_from(&slot.knobs);
                current.macro_names.clone_from(&slot.macro_names);
                current.preset.clone_from(&slot.preset);
            };
            replace(current);
            let track = current.track;
            for strips in [&mut self.strips, &mut self.midi_strips] {
                if let Some(slots) = strips.get_mut(&track)
                    && let Some(current) = slots.iter_mut().find(|item| item.id == slot.id)
                {
                    replace(current);
                }
            }
        }
        self
    }

    /// All clips, in id order.
    pub fn clips(&self) -> impl ExactSizeIterator<Item = &Clip> {
        let clips = self.clips.values();
        #[cfg(any(test, feature = "clip-visits"))]
        let clips = clips.inspect(|_| CLIP_VISITS.set(CLIP_VISITS.get() + 1));
        clips
    }

    /// The regions of a track by start, and by id where they start together.
    pub fn placed_on(&self, track: TrackId) -> &[Placed] {
        self.placed.get(&track).map_or(&[], Vec::as_slice)
    }

    /// Where the next region on the track starts, up to which this one can loop.
    pub fn next_start(&self, clip: &Clip) -> Option<Ticks> {
        let lane = self.placed_on(clip.track);
        let next = lane.partition_point(|placed| placed.start <= clip.start);
        lane.get(next).map(|placed| placed.start)
    }

    /// Regions that start at this tick, in id order.
    pub(crate) fn starting_at(&self, track: TrackId, start: Ticks) -> impl Iterator<Item = &Clip> {
        let lane = self.placed_on(track);
        let first = lane.partition_point(|placed| placed.start < start);
        let placed = lane[first..]
            .iter()
            .take_while(move |placed| placed.start == start);
        #[cfg(any(test, feature = "clip-visits"))]
        let placed = placed.inspect(|_| CLIP_VISITS.set(CLIP_VISITS.get() + 1));
        placed.filter_map(move |placed| self.clip(placed.id))
    }

    /// In the order of their ids.
    pub fn tracks_with_clips(&self) -> impl Iterator<Item = TrackId> {
        self.placed.keys().copied()
    }

    /// Where regions lie, for edits and the window. For playback use [`Self::played_on`].
    pub fn clips_on(&self, track: TrackId) -> impl Iterator<Item = &Clip> {
        self.clips().filter(move |clip| clip.track == track)
    }

    /// What this track plays: its own regions first, then those from main tracks around it.
    /// A main track plays nothing itself. Edits and the window ask [`Self::clips_on`].
    pub fn played_on(&self, track: TrackId) -> impl Iterator<Item = &Clip> {
        let own = self.track(track).filter(|t| t.kind.has_clips());
        let own = own.into_iter().flat_map(|t| self.clips_on(t.id));
        own.chain(self.layers.get(&track).into_iter().flatten())
    }

    /// Each region once for each track that plays it.
    pub fn all_played(&self) -> impl Iterator<Item = &Clip> {
        let own = self.clips().filter(|clip| {
            let track = self.track(clip.track);
            track.is_some_and(|t| t.kind.has_clips())
        });
        own.chain(self.layers.values().flatten())
    }

    /// The region as this track plays it. If it does not, as in a job from before an edit, the
    /// region as it lies.
    pub fn played(&self, id: ClipId, track: TrackId) -> Option<&Clip> {
        // A return has what its instrument plays.
        let input = self.track(track).and_then(|t| t.input);
        let player = input.map_or(track, |(instrument, _)| instrument);
        let from_above = self.layers.get(&player).and_then(|clips| {
            let at = clips.binary_search_by_key(&id, |c| c.id).ok()?;
            clips.get(at)
        });
        from_above.or_else(|| self.clip(id))
    }

    /// The instruments inside this main track, in row order, including nested stacks.
    pub fn players(&self, main: TrackId) -> impl Iterator<Item = TrackId> {
        self.track(main)
            .filter(|t| t.kind == TrackKind::Bus)
            .into_iter()
            .flat_map(move |_| self.descendants(main))
            .filter(|id| self.tracks[id].kind == TrackKind::Instrument)
    }

    pub fn source(&self, id: SourceId) -> Option<&Source> {
        self.sources.get(&id)
    }

    /// The recording that an audio clip plays.
    pub fn recording(&self, id: SourceId) -> Option<&Recording> {
        match &self.source(id)?.kind {
            SourceKind::Recording(recording) => Some(recording),
            SourceKind::Midi { .. } => None,
        }
    }

    /// The notes of a MIDI source, sorted by start and key, also those outside
    /// of every clip. The list is shared: it stays the same allocation until a
    /// note in it changes.
    pub fn notes(&self, source: SourceId) -> Arc<Vec<Note>> {
        let events = self.events.get(&source);
        events.map(|e| e.notes.clone()).unwrap_or_default()
    }

    /// The controller events of a MIDI source, sorted by time.
    pub fn controls(&self, source: SourceId) -> Arc<Vec<Control>> {
        let events = self.events.get(&source);
        events.map(|e| e.controls.clone()).unwrap_or_default()
    }

    pub fn version(&self, id: VersionId) -> Option<&Version> {
        self.versions.get(id)
    }

    /// All versions of a source, the newest last.
    pub fn versions_of(&self, source: SourceId) -> impl DoubleEndedIterator<Item = &Version> {
        let ids = self.versions.by_source.get(&source);
        let ids = ids.map_or(&[][..], Vec::as_slice).iter();
        ids.filter_map(|id| self.versions.get(*id))
    }

    /// Whether something was rendered through this plug-in.
    pub fn was_rendered_through(&self, slot: SlotId) -> bool {
        let mut versions = self.versions.all.values();
        versions.any(|(_, version)| version.slots.contains(&slot)) || self.prints.has_used(slot)
    }

    pub fn person(&self, id: PersonId) -> Option<&Person> {
        self.people.get(&id)
    }

    pub fn people(&self) -> impl ExactSizeIterator<Item = &Person> {
        self.people.values()
    }

    /// Where the last clip ends, with the repeats of loops that have an end.
    pub fn end(&self) -> Ticks {
        self.end
    }
}

impl Versions {
    pub fn get(&self, id: VersionId) -> Option<&Version> {
        self.all.get(&id).map(|(_, version)| version)
    }

    pub fn insert(&mut self, created: ChangeId, version: Version) {
        let id = version.id;
        let (recipe, source) = (version.recipe, version.source);
        if self.all.insert(id, (created, version)).is_some() {
            // Only its name can have changed.
            return;
        }
        let age = |id: &VersionId| (self.all.get(id).map(|(created, _)| *created), *id);
        let newer = |old: Option<&VersionId>| match old {
            Some(old) if age(old) > age(&id) => *old,
            _ => id,
        };
        let by_recipe = newer(self.by_recipe.get(&recipe.full));
        let by_music = newer(self.by_music.get(&recipe.without_tempo));
        let versions = self.by_source.entry(source).or_default();
        versions.insert(versions.partition_point(|old| age(old) < age(&id)), id);
        self.by_recipe.insert(recipe.full, by_recipe);
        self.by_music.insert(recipe.without_tempo, by_music);
    }
}
